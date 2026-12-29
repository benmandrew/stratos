//! The rail network: which nodes there are, how they link, and the
//! quickest way between them.
//!
//! All of it is derived from the player's finished rail structures and
//! the terrain and the other structures, so it is neither saved nor
//! hashed. [`refresh`] looks at a player's network again only when the set
//! of structures changes.

use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use crate::codec::{DecodeError, Persist, Reader, Writer};
use crate::economy::MAX_PLAYERS;
use crate::engineers::Job;
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::nav::{CELL_M, NavGrid, cell_flags};
use crate::sim::Sim;
use crate::structure_types::{StructureKind, StructureType, StructureTypeId};
use crate::structures::{Footprint, StructureHandle};
use crate::units::EntityId;

/// The longest link between two nodes, centre to centre, in metres.
pub const LINK_M: f32 = 200.0;
/// The ground under a link is checked this often, in metres: half a cell.
const SAMPLE_M: f32 = 5.0;

/// Half the width of the ground track takes, in metres: its bed and a
/// little room.
pub const TRACK_HALF_M: f32 = 3.0;
/// Navigation cells per side of a bucket of [`Obstacles`].
const BUCKET_CELLS: u32 = 16;

/// "No way on" in [`Field::next`].
pub(crate) const NOWHERE: u32 = u32::MAX;

/// Whether a structure type is a node of a rail network: a hub, a
/// junction or a Lattice extractor.
pub fn is_rail(t: &StructureType) -> bool {
    match t.kind {
        StructureKind::RailHub | StructureKind::RailJunction => true,
        StructureKind::MassExtractor => t.faction == Some(Faction::Lattice),
        _ => false,
    }
}

/// Whether a link fits between two points: at most [`LINK_M`] apart, over
/// ground a land unit can cross. Structures are left to [`Obstacles`]. The
/// grid gives only its terrain flags, so one built from the heightmap
/// alone gives the simulation's answer.
pub fn track_fits(nav: &NavGrid, a: Vec2, b: Vec2) -> bool {
    let d = b - a;
    let len2 = d.length_squared();
    if len2 > LINK_M * LINK_M {
        return false;
    }
    let n = (len2.sqrt() / SAMPLE_M) as u32 + 1;
    (0..=n).all(|k| {
        let p = a + d * (k as f32 / n as f32);
        nav.flags(nav.cell_at(p)) & cell_flags::TERRAIN == 0
    })
}

/// Whether track runs past a structure of a type, instead of through it.
/// It may cross a junction, which lies flat under it.
pub fn in_the_way(t: &StructureType) -> bool {
    t.kind != StructureKind::RailJunction
}

/// Whether track from `a` to `b` would run over a footprint. It does not
/// count as over the one it starts or ends in.
pub fn track_crosses(fp: &Footprint, a: Vec2, b: Vec2) -> bool {
    let (lo, hi) = fp.bounds();
    let inside = |p: Vec2| p.x >= lo.x && p.x <= hi.x && p.y >= lo.y && p.y <= hi.y;
    if inside(a) || inside(b) {
        return false;
    }
    // The part of the line within the footprint, grown by the track's half
    // width, first along x and then along y.
    let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
    for (p, d, lo, hi) in [(a.x, b.x - a.x, lo.x, hi.x), (a.y, b.y - a.y, lo.y, hi.y)] {
        let (lo, hi) = (lo - TRACK_HALF_M, hi + TRACK_HALF_M);
        if d == 0.0 {
            if p <= lo || p >= hi {
                return false;
            }
            continue;
        }
        let (u, v) = ((lo - p) / d, (hi - p) / d);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
    }
    t0 < t1
}

/// The footprints that track must go round, by area.
#[derive(Clone, Debug, Default)]
pub struct Obstacles(BTreeMap<(u32, u32), Vec<Footprint>>);

impl Obstacles {
    /// The structures among `of` that are [`in_the_way`].
    pub fn new(of: impl IntoIterator<Item = (StructureTypeId, Footprint)>) -> Self {
        let mut out = Self::default();
        for (t, fp) in of {
            if in_the_way(t.def()) {
                out.add(fp);
            }
        }
        out
    }

    fn add(&mut self, fp: Footprint) {
        for y in fp.y0 / BUCKET_CELLS..=(fp.y0 + fp.h) / BUCKET_CELLS {
            for x in fp.x0 / BUCKET_CELLS..=(fp.x0 + fp.w) / BUCKET_CELLS {
                self.0.entry((x, y)).or_default().push(fp);
            }
        }
    }

    /// Whether track from `a` to `b` would run over none of them.
    pub fn clear(&self, a: Vec2, b: Vec2) -> bool {
        let bucket = |v: f32| (v.max(0.0) / (BUCKET_CELLS as f32 * CELL_M)) as u32;
        let (lo, hi) = (
            Vec2::new(a.x.min(b.x), a.y.min(b.y)),
            Vec2::new(a.x.max(b.x), a.y.max(b.y)),
        );
        let r = TRACK_HALF_M;
        (bucket(lo.y - r)..=bucket(hi.y + r)).all(|y| {
            (bucket(lo.x - r)..=bucket(hi.x + r)).all(|x| {
                (self.0.get(&(x, y))).is_none_or(|v| !v.iter().any(|fp| track_crosses(fp, a, b)))
            })
        })
    }
}

/// A finished rail structure.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub id: EntityId,
    pub handle: StructureHandle,
    pub pos: Vec2,
    pub hub: bool,
    /// The number of its connected part of the network.
    pub part: u32,
    /// Whether that part has a hub.
    pub linked: bool,
    /// The nodes it links to, by index, and how far each is.
    pub links: Vec<(u32, f32)>,
}

/// The quickest way from every node to one of them.
#[derive(Clone, Debug)]
pub(crate) struct Field {
    /// Metres of track to the target; infinite if there is no way.
    pub dist: Vec<f32>,
    /// The next node on the way, or [`NOWHERE`].
    pub next: Vec<u32>,
}

/// One player's network, its nodes sorted by ID.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlayerNet {
    signature: u64,
    /// The pairs of nodes the terrain lets link, and those of them that no
    /// structure is in the way of.
    spans: Vec<(usize, usize)>,
    open: Vec<(usize, usize)>,
    pub nodes: Vec<Node>,
    fields: BTreeMap<u32, Arc<Field>>,
}

impl PlayerNet {
    /// The index of the node of a structure ID.
    pub fn find(&self, id: EntityId) -> Option<u32> {
        let k = self.nodes.binary_search_by_key(&id, |n| n.id).ok()?;
        Some(k as u32)
    }

    /// The quickest ways to node `to`, worked out once per network.
    pub fn field(&mut self, to: u32) -> Arc<Field> {
        if let Some(f) = self.fields.get(&to) {
            return Arc::clone(f);
        }
        let f = Arc::new(ways_to(&self.nodes, to));
        self.fields.insert(to, Arc::clone(&f));
        f
    }
}

/// Every player's network. A cache: saving writes nothing, and loading
/// rebuilds it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Net {
    pub players: [PlayerNet; MAX_PLAYERS],
    /// The same for one set of structures that track goes round.
    obstacles: u64,
}

impl Persist for Net {
    fn put(&self, _: &mut Writer) {}
    fn get(_: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self::default())
    }
}

/// Networks are derived, so they never make two states differ.
impl PartialEq for Net {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Brings every Lattice player's network up to date with its finished
/// structures.
pub(super) fn refresh(sim: &mut Sim) {
    let on: Vec<u8> = (0..MAX_PLAYERS as u8)
        .filter(|&p| sim.faction(p) == Faction::Lattice)
        .collect();
    if on.is_empty() {
        return;
    }
    let s = &sim.structures;
    // The same for one set of structures whatever their row order.
    let mut signature = [0u64; MAX_PLAYERS];
    let mut obstacles = 0u64;
    for j in 0..s.len() {
        let mut h = StateHasher::new();
        h.write_u64(s.id[j].0);
        let id = h.finish() | 1;
        if s.is_complete(j)
            && is_rail(s.stype[j].def())
            && let Some(x) = signature.get_mut(usize::from(s.owner[j]))
        {
            *x = x.wrapping_add(id);
        }
        if blocks_track(sim, j) {
            obstacles = obstacles.wrapping_add(id);
        }
    }
    let moved = sim.lattice.net.obstacles != obstacles;
    sim.lattice.net.obstacles = obstacles;
    let mut around: Option<Obstacles> = None;
    for p in on {
        let k = usize::from(p);
        let new = sim.lattice.net.players[k].signature != signature[k];
        if !new && !moved {
            continue;
        }
        let around = around.get_or_insert_with(|| {
            let rows = (0..s.len()).filter(|&j| blocks_track(sim, j));
            Obstacles::new(rows.map(|j| (s.stype[j], s.footprint[j])))
        });
        let mut nodes = if new { nodes_of(sim, p) } else { Vec::new() };
        let net = &mut sim.lattice.net.players[k];
        let old = if new { &nodes } else { &net.nodes };
        let at: Vec<Vec2> = old.iter().map(|n| n.pos).collect();
        let spans = if new {
            pairs(&sim.nav, &at)
        } else {
            std::mem::take(&mut net.spans)
        };
        let mut open = spans.clone();
        open.retain(|&(a, b)| around.clear(at[a], at[b]));
        if !new && open == net.open {
            net.spans = spans;
            continue;
        }
        if !new {
            nodes = std::mem::take(&mut net.nodes);
        }
        link(&mut nodes, &open);
        *net = PlayerNet {
            signature: signature[k],
            spans,
            open,
            nodes,
            fields: BTreeMap::new(),
        };
    }
}

/// Whether the structure in row `j` is in the way of track. An unfinished
/// rail structure is not, so that one built on track, such as an extractor
/// on a deposit it crosses, cuts nothing before it can link.
fn blocks_track(sim: &Sim, j: usize) -> bool {
    let s = &sim.structures;
    let t = s.stype[j].def();
    in_the_way(t) && (s.is_complete(j) || !is_rail(t))
}

/// A player's finished nodes, by ID, with no links yet.
fn nodes_of(sim: &Sim, p: u8) -> Vec<Node> {
    let s = &sim.structures;
    let mut nodes: Vec<Node> = (0..s.len())
        .filter(|&j| s.owner[j] == p && s.is_complete(j) && is_rail(s.stype[j].def()))
        .map(|j| Node {
            id: s.id[j],
            handle: s.handle_at(j),
            pos: s.footprint[j].centre(),
            hub: s.stype[j].def().kind == StructureKind::RailHub,
            part: 0,
            linked: false,
            links: Vec::new(),
        })
        .collect();
    nodes.sort_unstable_by_key(|n| n.id);
    nodes
}

/// Links the nodes by the pairs given, and works out their parts.
fn link(nodes: &mut [Node], open: &[(usize, usize)]) {
    for n in nodes.iter_mut() {
        n.links.clear();
    }
    for &(a, b) in open {
        let d = (nodes[a].pos - nodes[b].pos).length();
        nodes[a].links.push((b as u32, d));
        nodes[b].links.push((a as u32, d));
    }
    let edges = |k: usize| nodes[k].links.iter().map(|l| l.0 as usize).collect();
    let part = parts(nodes.len(), edges);
    let n = part.iter().map(|&c| c as usize + 1).max().unwrap_or(0);
    let mut hub = vec![false; n];
    for (node, &c) in nodes.iter_mut().zip(&part) {
        node.part = c;
        hub[c as usize] |= node.hub;
    }
    for node in nodes {
        node.linked = hub[node.part as usize];
    }
}

/// The pairs of points the terrain lets link, each once, in order.
pub(super) fn pairs(nav: &NavGrid, at: &[Vec2]) -> Vec<(usize, usize)> {
    // Sorted by x, each point need look only as far as a link reaches.
    let mut order: Vec<usize> = (0..at.len()).collect();
    order.sort_unstable_by(|&a, &b| at[a].x.total_cmp(&at[b].x).then(a.cmp(&b)));
    let mut out = Vec::new();
    for (k, &a) in order.iter().enumerate() {
        for &b in &order[k + 1..] {
            if at[b].x - at[a].x > LINK_M {
                break;
            }
            let (lo, hi) = (a.min(b), a.max(b));
            if track_fits(nav, at[lo], at[hi]) {
                out.push((lo, hi));
            }
        }
    }
    out.sort_unstable();
    out
}

/// Numbers the connected parts of a graph of `n` nodes, in node order.
pub(super) fn parts(n: usize, edges: impl Fn(usize) -> Vec<usize>) -> Vec<u32> {
    let mut part = vec![u32::MAX; n];
    let mut next = 0;
    for k in 0..n {
        if part[k] != u32::MAX {
            continue;
        }
        part[k] = next;
        let mut open = vec![k];
        while let Some(a) = open.pop() {
            for b in edges(a) {
                if part[b] == u32::MAX {
                    part[b] = next;
                    open.push(b);
                }
            }
        }
        next += 1;
    }
    part
}

/// An open node of a search: the cheapest first, then the lowest index.
#[derive(PartialEq)]
pub(super) struct Open {
    pub cost: f32,
    pub at: u32,
}

impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.cost.total_cmp(&self.cost).then(o.at.cmp(&self.at))
    }
}

/// Dijkstra's search from `to` over the links.
fn ways_to(nodes: &[Node], to: u32) -> Field {
    let mut f = Field {
        dist: vec![f32::INFINITY; nodes.len()],
        next: vec![NOWHERE; nodes.len()],
    };
    f.dist[to as usize] = 0.0;
    let mut open = BinaryHeap::from([Open { cost: 0.0, at: to }]);
    while let Some(Open { cost, at }) = open.pop() {
        if cost > f.dist[at as usize] {
            continue;
        }
        for &(b, len) in &nodes[at as usize].links {
            let d = cost + len;
            if d < f.dist[b as usize] {
                f.dist[b as usize] = d;
                f.next[b as usize] = at;
                open.push(Open { cost: d, at: b });
            }
        }
    }
    f
}

impl Sim {
    /// Whether a structure of a type may not stand on a footprint because
    /// the player's own track runs over it: track between finished rail
    /// structures and, with `planned`, between unfinished and ordered ones.
    /// Junctions and extractors may stand on track, which then links to
    /// them.
    pub(crate) fn on_track(
        &self,
        player: u8,
        stype: StructureTypeId,
        fp: Footprint,
        planned: bool,
    ) -> bool {
        let t = stype.def();
        if self.faction(player) != Faction::Lattice
            || !in_the_way(t)
            || t.kind == StructureKind::MassExtractor
        {
            return false;
        }
        if !planned {
            let net = &self.lattice.net.players[usize::from(player)];
            return (net.open.iter())
                .any(|&(a, b)| track_crosses(&fp, net.nodes[a].pos, net.nodes[b].pos));
        }
        let s = &self.structures;
        // A link over the footprint starts and ends this near it.
        let near = |o: &Footprint| fp.distance(o.centre()) <= LINK_M;
        let mut nodes: Vec<Vec2> = Vec::new();
        for j in 0..s.len() {
            if s.owner[j] == player && is_rail(s.stype[j].def()) && near(&s.footprint[j]) {
                nodes.push(s.footprint[j].centre());
            }
        }
        let u = &self.units;
        for i in (0..u.len()).filter(|&i| u.owner[i] == player) {
            for job in &u.work[i].jobs {
                if let Job::Build { stype, footprint } = job
                    && is_rail(stype.def())
                    && near(footprint)
                {
                    nodes.push(footprint.centre());
                }
            }
        }
        nodes.iter().enumerate().any(|(k, &a)| {
            nodes[k + 1..].iter().any(|&b| {
                track_crosses(&fp, a, b) && track_fits(&self.nav, a, b) && self.track_clear(a, b)
            })
        })
    }

    /// Whether no structure is in the way of track from `a` to `b`.
    pub fn track_clear(&self, a: Vec2, b: Vec2) -> bool {
        let s = &self.structures;
        !(0..s.len()).any(|j| in_the_way(s.stype[j].def()) && track_crosses(&s.footprint[j], a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_crosses_what_it_runs_over() {
        // 100 to 130 m each way.
        let fp = Footprint {
            x0: 10,
            y0: 10,
            w: 3,
            h: 3,
        };
        let at = Vec2::new;
        let crosses = |a, b| {
            let there = track_crosses(&fp, a, b);
            assert_eq!(there, track_crosses(&fp, b, a));
            let mut o = Obstacles::default();
            o.add(fp);
            assert_eq!(there, !o.clear(a, b));
            there
        };
        assert!(crosses(at(50.0, 115.0), at(200.0, 115.0)));
        assert!(crosses(at(115.0, 50.0), at(115.0, 200.0)));
        assert!(crosses(at(80.0, 90.0), at(180.0, 160.0)));
        // Its bed touches the edge, or passes clear of it.
        assert!(crosses(at(50.0, 132.0), at(200.0, 132.0)));
        assert!(!crosses(at(50.0, 134.0), at(200.0, 134.0)));
        assert!(!crosses(at(97.0, 60.0), at(60.0, 97.0)));
        // It stops short, or starts inside.
        assert!(!crosses(at(20.0, 115.0), at(90.0, 115.0)));
        assert!(!crosses(at(115.0, 115.0), at(200.0, 115.0)));
    }
}
