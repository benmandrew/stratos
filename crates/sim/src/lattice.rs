//! Lattice mechanics: rail, riding, assembly lines and the railway gun.
//!
//! - [`net`]: the network of finished hubs, junctions and extractors, and
//!   the ways between them. An extractor pays only while its part of the
//!   network has a hub.
//! - [`route`]: the junctions that link a new extractor or hub.
//! - [`ride`]: long orders for land units go by rail.
//! - [`line`]: factories that keep building one type speed up.
//! - [`gun`]: a unit that keeps to the track.
//!
//! The types are in `unit_types/lattice.rs` and `structure_types/lattice.rs`.
//! See `docs/factions.md` for the rules.

pub(crate) mod gun;
pub(crate) mod line;
pub(crate) mod net;
pub(crate) mod ride;
pub(crate) mod route;
pub(crate) mod view;

use crate::codec::persist_struct;
use crate::economy::MAX_PLAYERS;
use crate::events::{Event, EventKind};
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::sim::{Sim, site_footprint};
use crate::structure_types::{StructureKind, StructureTypeId};
use crate::transports::Passenger;
use crate::units::EntityId;

/// Constants the mechanics depend on, for the balance fingerprint.
pub(crate) const BALANCE: &[f32] = &[
    net::LINK_M,
    net::TRACK_HALF_M,
    ride::RAIL_SPEED,
    ride::BOARD_COUNT as f32,
    ride::BOARD_PERIOD as f32,
    ride::BOARD_M,
    ride::RAIL_GAIN,
    ride::MIN_RIDE_M,
    ride::GATHER_TICKS as f32,
    ride::MAX_RIDER_M,
    line::LINE_STEP,
    line::LINE_MAX,
    line::LINE_IDLE_TICKS as f32,
    gun::DEPLOY_TICKS as f32,
    gun::SITE_TRACK_M,
    gun::ON_TRACK_M,
    ride::ENTRY_HUBS as f32,
    ride::CLOSE_UP_PERIOD as f32,
    route::GRID_CELLS as f32,
    route::MAX_EXPANSIONS as f32,
    route::JUNCTION_COST,
    route::NEAR_TARGETS as f32,
];

/// The state of Lattice's mechanics.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// Per player, units carried by rail.
    pub uses: [u64; MAX_PLAYERS],
    /// Journeys by rail under way, sorted by ID.
    pub trips: Vec<ride::Trip>,
    /// Factories' runs of one type, sorted by factory.
    pub lines: Vec<line::Line>,
    /// Railway guns, sorted by ID.
    pub guns: Vec<gun::Gun>,
    /// Derived: see [`net`].
    pub net: net::Net,
}
persist_struct!(State {
    uses,
    trips,
    lines,
    guns,
    net
});

impl State {
    /// Player `p`'s count for reports; see [`Sim::mechanic_uses`].
    pub fn uses(&self, p: u8) -> u64 {
        self.uses.get(usize::from(p)).copied().unwrap_or(0)
    }

    /// The trip that group `id` walks to board, by index.
    pub fn trip(&self, id: u32) -> Option<usize> {
        self.trips.binary_search_by_key(&id, |t| t.id).ok()
    }

    /// Every unit on the rails, with its owner.
    pub fn riders(&self) -> impl Iterator<Item = (u8, &Passenger)> {
        self.trips
            .iter()
            .flat_map(|t| t.riders.iter().map(move |r| (t.owner, &r.unit)))
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        for &n in &self.uses {
            h.write_u64(n);
        }
        h.write_u64(self.trips.len() as u64);
        for t in &self.trips {
            t.hash_into(h);
        }
        h.write_u64(self.lines.len() as u64);
        for l in &self.lines {
            l.hash_into(h);
        }
        h.write_u64(self.guns.len() as u64);
        for g in &self.guns {
            g.hash_into(h);
        }
    }
}

/// Checks loaded state, once types and owners are known to be valid.
pub(crate) fn validate(sim: &Sim) -> Result<(), String> {
    for (p, &n) in sim.lattice.uses.iter().enumerate() {
        if n > 0 && sim.faction(p as u8) != Faction::Lattice {
            return Err(format!(
                "player {p} is not Lattice, but has used it {n} times"
            ));
        }
    }
    ride::validate(sim)?;
    line::validate(sim)?;
    gun::validate(sim)
}

/// Phase 2, after the engineers and before targets, plans and routes, so
/// that orders given here are routed in the same tick.
pub(crate) fn unit_logic(sim: &mut Sim) {
    if sim.tick == 0 {
        free_hubs(sim);
    }
}

/// First tick: each Lattice player whose commander is about to appear
/// gets a finished hub at its start.
fn free_hubs(sim: &mut Sim) {
    for p in 0..MAX_PLAYERS as u8 {
        let Some(&start) = sim.map_info.starts.get(usize::from(p)) else {
            return;
        };
        let begins = sim.events.events.iter().any(|e| {
            matches!(e.kind, EventKind::Spawn { owner, unit_type, .. }
                if owner == p && unit_type.is_commander())
        });
        if sim.faction(p) != Faction::Lattice || !begins {
            continue;
        }
        let stype = StructureTypeId::LATTICE_HUB;
        let site = site_footprint(&sim.nav, &sim.heightmap, &sim.map_info, stype, start);
        if let Some(footprint) = site {
            sim.events.push(Event {
                target: EntityId::NONE,
                source: EntityId::NONE,
                seq: u32::MAX - u32::from(p),
                kind: EventKind::PlaceStructure {
                    owner: p,
                    stype,
                    footprint,
                    complete: true,
                    engineer: None,
                },
            });
        }
    }
}

/// Phase 6, after the queued events and before references to dead units
/// are dropped: the place to add or remove units and structures. Returns
/// whether it removed any.
pub(crate) fn resolve(sim: &mut Sim) -> bool {
    net::refresh(sim);
    gun::forget_dead(sim);
    sim.run_trips()
}

/// Phase 7: changes each player's income of mass and energy, in units per
/// second, before the income multiplier. Extractors with no way to a hub
/// pay nothing.
pub(crate) fn income(sim: &Sim, mass: &mut [f32; MAX_PLAYERS], _energy: &mut [f32; MAX_PLAYERS]) {
    let s = &sim.structures;
    for j in 0..s.len() {
        let t = s.stype[j].def();
        let p = usize::from(s.owner[j]);
        if t.kind == StructureKind::MassExtractor
            && net::is_rail(t)
            && s.is_complete(j)
            && s.upgrade[j].is_none()
            && p < MAX_PLAYERS
            && !sim.is_linked(j)
        {
            mass[p] -= t.mass_income;
        }
    }
}

/// End of the tick: brings the network up to date with the structures the
/// economy finished, for the next tick's orders, and ages the assembly
/// lines.
pub(crate) fn end_tick(sim: &mut Sim) {
    net::refresh(sim);
    line::age(sim);
}

/// After a load: rebuilds what is derived.
pub(crate) fn rebuild(sim: &mut Sim) {
    net::refresh(sim);
}

impl Sim {
    /// Whether the structure in row `j` is a finished node of its owner's
    /// rail network, in a part with a hub.
    pub(crate) fn is_linked(&self, j: usize) -> bool {
        let s = &self.structures;
        self.lattice
            .net
            .players
            .get(usize::from(s.owner[j]))
            .and_then(|net| net.find(s.id[j]).map(|k| net.nodes[k as usize].linked))
            .unwrap_or(false)
    }

    /// A player's rail network: every finished node with where it stands
    /// and whether it is linked to a hub, and every link once, by the
    /// indices of its ends.
    pub fn rail(&self, player: u8) -> RailView {
        let mut view = RailView::default();
        let Some(net) = self.lattice.net.players.get(usize::from(player)) else {
            return view;
        };
        for (k, n) in net.nodes.iter().enumerate() {
            view.nodes.push(RailNode {
                structure: n.handle,
                pos: n.pos,
                hub: n.hub,
                linked: n.linked,
            });
            let later = n.links.iter().filter(|l| l.0 as usize > k);
            view.links.extend(later.map(|l| (k as u32, l.0)));
        }
        view
    }

    /// Units on the rails, of every player: how many, for counts.
    pub fn riding(&self) -> impl Iterator<Item = (u8, &Passenger)> {
        self.lattice.riders()
    }
}

/// A finished node of a player's rail network.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RailNode {
    pub structure: crate::structures::StructureHandle,
    pub pos: Vec2,
    pub hub: bool,
    /// Whether track joins it to a finished hub.
    pub linked: bool,
}

/// A player's rail network, as [`Sim::rail`] gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RailView {
    /// Sorted by structure ID.
    pub nodes: Vec<RailNode>,
    /// Pairs of node indices, the lower first.
    pub links: Vec<(u32, u32)>,
}
