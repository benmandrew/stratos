//! The rail network: which nodes there are, how they link, and the
//! quickest way between them.
//!
//! All of it is derived from the player's finished rail structures and
//! the terrain, so it is neither saved nor hashed. [`refresh`] rebuilds a
//! player's network only when the set of its finished nodes changes.

use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use crate::codec::{DecodeError, Persist, Reader, Writer};
use crate::economy::MAX_PLAYERS;
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::nav::{NavGrid, cell_flags};
use crate::sim::Sim;
use crate::structure_types::{StructureKind, StructureType};
use crate::structures::StructureHandle;
use crate::units::EntityId;

/// The longest link between two nodes, centre to centre, in metres.
pub const LINK_M: f32 = 200.0;
/// The ground under a link is checked this often, in metres: half a cell.
const SAMPLE_M: f32 = 5.0;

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
/// ground a land unit can cross. Structures do not matter: track runs
/// past them. The grid gives only its terrain flags, so one built from
/// the heightmap alone gives the simulation's answer.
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
pub(crate) struct Net(pub [PlayerNet; MAX_PLAYERS]);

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
    // The same for one set of nodes whatever their row order.
    let mut signature = [0u64; MAX_PLAYERS];
    for j in 0..s.len() {
        if s.is_complete(j) && is_rail(s.stype[j].def()) {
            let mut h = StateHasher::new();
            h.write_u64(s.id[j].0);
            if let Some(x) = signature.get_mut(usize::from(s.owner[j])) {
                *x = x.wrapping_add(h.finish() | 1);
            }
        }
    }
    for p in on {
        let k = usize::from(p);
        if sim.lattice.net.0[k].signature != signature[k] {
            sim.lattice.net.0[k] = PlayerNet {
                signature: signature[k],
                nodes: build(sim, p),
                fields: BTreeMap::new(),
            };
        }
    }
}

fn build(sim: &Sim, p: u8) -> Vec<Node> {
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
    let at: Vec<Vec2> = nodes.iter().map(|n| n.pos).collect();
    for (a, b) in pairs(&sim.nav, &at) {
        let d = (at[a] - at[b]).length();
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
    for node in &mut nodes {
        node.linked = hub[node.part as usize];
    }
    nodes
}

/// The pairs of points a link fits between, each once, in order.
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
