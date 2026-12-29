//! The decision function: one strategy per faction, over shared layers.
//!
//! [`think`] reads one [`Snapshot`] and returns commands. It keeps no
//! state between calls: what it has already ordered it reads back from the
//! snapshot, from its units' orders and its commands still pending in the
//! log. Every random choice comes from the counter-based generator, keyed
//! by the match seed, the snapshot tick and an AI stream. So the result is
//! a pure function of the snapshot.
//!
//! Each faction's strategy is the `plan` function of a module of its own:
//! [`bastion`], [`brood`] and [`lattice`]. Bastion's runs the two layers
//! below; the others may use them, or parts of them, or their own.
//!
//! - The strategic layer ([`economy`]) runs the base: extractors, power
//!   ahead of demand, storage, factories in one group per kind, engineers,
//!   upgrades through to T3, radar, turrets, and late in the match shield
//!   generators and long-range artillery.
//! - The operational layer ([`army`]) forms armies at a rally point and
//!   sends them in waves to a staging point short of the objective, where
//!   they gather and then attack together. The objective is the nearest
//!   known enemy structure, or, more often as the match goes on and always
//!   once the army is large, the enemy base. It also defends the base,
//!   scouts, and uses fighters, bombers and gunships. [`judge`] weighs the
//!   army against the known enemy and takes units out of fights they are
//!   losing; [`assault`] decides when and how an attack goes in. Fighting
//!   within an engagement is left to the units.
//! - Transports ([`transport`]) shuttle units from the rally point
//!   towards the staging point, on the player's side of the map and clear
//!   of known anti-air, and carry engineers to far deposits.

mod army;
mod assault;
mod bastion;
mod brood;
mod economy;
mod judge;
mod lattice;
mod raid;
#[cfg(test)]
mod scene;
mod scout;
mod transport;

use sim::nav::CELL_M;
use sim::rng::{rand_u64, unit_f32};
use sim::{
    CommandKind, Faction, Footprint, Job, OwnStructureInfo, OwnUnitInfo, StructureTypeId as S,
    UnitHandle, Vec2,
};

use crate::snapshot::Snapshot;

/// Random streams of the AI, apart from the simulation's own.
pub(crate) mod stream {
    pub const EXTRACTOR: u64 = 0xA100;
    pub const MIX: u64 = 0xA101;
    pub const RALLY: u64 = 0xA102;
    pub const JOIN: u64 = 0xA104;
    pub const PUSH: u64 = 0xA105;
    pub const SCOUT: u64 = 0xA106;
    pub const JITTER: u64 = 0xA107;
    pub const ASSAULT: u64 = 0xA108;
}

/// Units are kept this far from the map edge.
const EDGE_MARGIN_M: f32 = 150.0;
/// Navigation cells Bastion and Lattice keep free round each structure of
/// the base: the width a unit of clearance 2 needs, such as a heavy tank.
/// Without them up to a quarter of the army stood walled in.
const LANE_CELLS: u32 = 3;
/// Navigation cells per side of an occupancy bucket.
const BUCKET_CELLS: u32 = 16;

/// The commands for one snapshot. See the module documentation.
pub fn think(s: &Snapshot) -> Vec<CommandKind> {
    let Some(mut b) = Brain::new(s) else {
        return Vec::new();
    };
    match s.factions.get(s.player) {
        Faction::Bastion => bastion::plan(&mut b),
        Faction::Brood => brood::plan(&mut b),
        Faction::Lattice => lattice::plan(&mut b),
    }
    b.out
}

/// Known structures, by area, for placement: a grid of buckets, each a
/// chain of the footprints that reach into it.
struct Occupancy {
    cols: u32,
    rows: u32,
    /// The first link of each bucket's chain.
    heads: Vec<u32>,
    /// A footprint, and the next link.
    links: Vec<(Footprint, u32)>,
}

/// The end of a chain.
const NO_LINK: u32 = u32::MAX;

impl Occupancy {
    /// For a map of this size, in metres.
    fn new(extent: Vec2) -> Self {
        let side = BUCKET_CELLS as f32 * CELL_M;
        let (cols, rows) = ((extent.x / side) as u32 + 1, (extent.y / side) as u32 + 1);
        Self {
            cols,
            rows,
            heads: vec![NO_LINK; (cols * rows) as usize],
            links: Vec::new(),
        }
    }

    /// The buckets a footprint reaches into. One beyond the map counts for
    /// those at its edge.
    fn buckets(&self, fp: &Footprint) -> impl Iterator<Item = usize> + use<> {
        let (cols, rows) = (self.cols, self.rows);
        let col = |x: u32| (x / BUCKET_CELLS).min(cols - 1);
        let row = |y: u32| (y / BUCKET_CELLS).min(rows - 1);
        let (x0, x1) = (col(fp.x0), col(fp.x0 + fp.w.max(1) - 1));
        let (y0, y1) = (row(fp.y0), row(fp.y0 + fp.h.max(1) - 1));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (y * cols + x) as usize))
    }

    fn add(&mut self, fp: Footprint) {
        for b in self.buckets(&fp) {
            self.links.push((fp, self.heads[b]));
            self.heads[b] = self.links.len() as u32 - 1;
        }
    }

    fn overlaps(&self, fp: &Footprint) -> bool {
        self.buckets(fp).any(|b| {
            let mut at = self.heads[b];
            while let Some((other, next)) = self.links.get(at as usize) {
                if other.overlaps(fp) {
                    return true;
                }
                at = *next;
            }
            false
        })
    }
}

/// One think's working state.
pub(crate) struct Brain<'a> {
    s: &'a Snapshot,
    me: u8,
    tick: u32,
    /// The player's start.
    base: Vec2,
    /// The start of the nearest standing enemy.
    enemy_base: Vec2,
    /// Unit vector from the base towards the enemy base.
    forward: Vec2,
    /// Where new combat units gather.
    rally: Vec2,
    /// The rally point near the base, where aircraft gather.
    home_rally: Vec2,
    /// The fewest units a land wave leaves with.
    wave: usize,
    extent: Vec2,
    /// Own units named in pending commands, sorted.
    busy: Vec<UnitHandle>,
    /// Whether some handle in `busy` has each slot index. Few units are
    /// busy, so this settles most questions without a search.
    busy_slots: Vec<bool>,
    /// Structures engineers are on their way to build, or ordered to.
    planned: Vec<(S, Footprint)>,
    occupied: Occupancy,
    /// The links of the player's own track as planned, end to end; empty
    /// for a player that is not Lattice.
    track: Vec<(Vec2, Vec2)>,
    /// Navigation cells kept free round each new structure, where there is
    /// room.
    lane: u32,
    out: Vec<CommandKind>,
}

/// Unit handles a command names.
fn command_units(c: &CommandKind) -> &[UnitHandle] {
    match c {
        CommandKind::Move { units, .. }
        | CommandKind::AttackMove { units, .. }
        | CommandKind::Attack { units, .. }
        | CommandKind::AttackBlip { units, .. }
        | CommandKind::Waypoint { units, .. }
        | CommandKind::March { units, .. }
        | CommandKind::Guard { units, .. }
        | CommandKind::Stop { units }
        | CommandKind::Build { units, .. }
        | CommandKind::Repair { units, .. }
        | CommandKind::Reclaim { units, .. }
        | CommandKind::AreaReclaim { units, .. }
        | CommandKind::PatrolReclaim { units, .. }
        | CommandKind::Load { units, .. }
        | CommandKind::SendToFerry { units, .. }
        | CommandKind::Fuse { units }
        | CommandKind::DebugKill { units } => units,
        CommandKind::Unload { transports, .. } | CommandKind::Ferry { transports, .. } => {
            transports
        }
        CommandKind::QueueUnits { .. }
        | CommandKind::DequeueUnits { .. }
        | CommandKind::SetRepeat { .. }
        | CommandKind::GroupFactories { .. }
        | CommandKind::JoinGroup { .. }
        | CommandKind::LeaveGroup { .. }
        | CommandKind::SetRally { .. }
        | CommandKind::SetAutoFuse { .. }
        | CommandKind::Upgrade { .. }
        | CommandKind::Cancel { .. }
        | CommandKind::SetGridFocus { .. }
        | CommandKind::DebugStructure { .. }
        | CommandKind::DebugSpawn { .. }
        | CommandKind::DebugPlaceStructure { .. }
        | CommandKind::DebugRemoveStructure { .. } => &[],
    }
}

fn normalised(v: Vec2) -> Vec2 {
    let l = v.length();
    if l > 1e-3 { v / l } else { Vec2::new(0.0, 1.0) }
}

impl<'a> Brain<'a> {
    fn new(s: &'a Snapshot) -> Option<Self> {
        let me = s.player;
        if s.match_state.is_defeated(me) || s.match_state.result().is_some() {
            return None;
        }
        let info = &s.map.info;
        let base = info.starts.get(usize::from(me)).copied().or_else(|| {
            s.units
                .iter()
                .find(|u| u.info.unit_type.is_commander())
                .map(|u| u.info.pos.xy())
        })?;
        let enemy_base = s
            .match_state
            .standing()
            .filter(|&p| p != me)
            .filter_map(|p| info.starts.get(usize::from(p)).copied())
            .min_by(|a, b| (*a - base).length().total_cmp(&(*b - base).length()))?;
        let to_enemy = enemy_base - base;
        let forward = normalised(to_enemy);
        let rally = base + forward * (0.2 * to_enemy.length()).min(900.0);

        let mut busy: Vec<UnitHandle> = s
            .pending
            .iter()
            .flat_map(|c| command_units(&c.kind).iter().copied())
            .collect();
        // Units waiting to board a transport, or fusing, are spoken for too.
        busy.extend(
            s.units
                .iter()
                .filter(|u| u.board.is_some() || u.fusing.is_some())
                .map(|u| u.info.handle),
        );

        let slots = s.units.iter().map(|u| u.info.handle.index as usize + 1);
        let slots = slots.max().unwrap_or(0);

        let mut planned = Vec::new();
        for u in &s.units {
            for job in &u.jobs {
                if let Job::Build { stype, footprint } = *job {
                    planned.push((stype, footprint));
                }
            }
        }
        for c in &s.pending {
            if let CommandKind::Build {
                structure_type,
                pos,
                ..
            } = c.kind
                && let Some(fp) = s.map.site(structure_type, pos)
            {
                planned.push((structure_type, fp));
            }
        }
        let mut occupied = Occupancy::new(s.map.extent());
        for st in &s.structures {
            occupied.add(st.info.footprint);
        }
        for st in &s.enemy_structures {
            occupied.add(st.footprint);
        }
        for g in &s.ghosts {
            occupied.add(g.footprint);
        }
        for &(_, fp) in &planned {
            occupied.add(fp);
        }
        let mut brain = Self {
            s,
            me,
            tick: s.tick,
            base,
            enemy_base,
            forward,
            rally,
            home_rally: rally,
            wave: army::wave_min(s.tick),
            extent: s.map.extent(),
            busy: Vec::new(),
            busy_slots: vec![false; slots],
            planned,
            occupied,
            track: Vec::new(),
            lane: 0,
            out: Vec::new(),
        };
        brain.mark_busy(&busy);
        Some(brain)
    }

    fn is_busy(&self, h: UnitHandle) -> bool {
        // A slot beyond those of the own units on the map is not known.
        let slot = self.busy_slots.get(h.index as usize);
        slot.is_none_or(|&b| b) && self.busy.binary_search(&h).is_ok()
    }

    /// Marks units as named by a command of this think.
    fn mark_busy(&mut self, units: &[UnitHandle]) {
        for h in units {
            if let Some(slot) = self.busy_slots.get_mut(h.index as usize) {
                *slot = true;
            }
        }
        self.busy.extend_from_slice(units);
        self.busy.sort_unstable();
    }

    /// Own units that no pending command names, and that neither wait to
    /// board a transport nor fuse.
    fn free_units(&self) -> impl Iterator<Item = &'a OwnUnitInfo> + '_ {
        self.s.units.iter().filter(|u| !self.is_busy(u.info.handle))
    }

    fn structures(&self) -> &'a [OwnStructureInfo] {
        &self.s.structures
    }

    fn push(&mut self, kind: CommandKind) {
        self.out.push(kind);
    }

    /// Plans a structure: later placement checks in this think avoid it.
    fn plan(&mut self, t: S, fp: Footprint) {
        self.planned.push((t, fp));
        self.occupied.add(fp);
    }

    /// A random value keyed by this think, an entity and a stream.
    fn rand(&self, entity: u64, stream: u64) -> u64 {
        rand_u64(
            self.s.seed,
            self.tick,
            entity ^ (u64::from(self.me) << 56),
            stream,
        )
    }

    /// A uniformly random point in the unit disc.
    fn disc(&self, entity: u64, stream: u64) -> Vec2 {
        let r = self.rand(entity, stream);
        let radius = unit_f32(r).sqrt();
        let angle = unit_f32(r << 24) * std::f32::consts::TAU;
        Vec2::new(libm::cosf(angle), libm::sinf(angle)) * radius
    }

    fn clamp(&self, p: Vec2) -> Vec2 {
        let m = Vec2::new(EDGE_MARGIN_M, EDGE_MARGIN_M);
        p.clamp(m, self.extent - m)
    }

    /// The points of a square grid out to `reach` steps each way, nearest
    /// first. Of points equally far, the one towards the base's own side of
    /// the map comes first, so that two bases facing each other lay out their
    /// structures as mirror images and neither place has an advantage.
    fn offsets(&self, reach: i32) -> Vec<Vec2> {
        let mut steps: Vec<(i32, i32)> = (-reach..=reach)
            .flat_map(|i| (-reach..=reach).map(move |j| (i, j)))
            .collect();
        steps.sort_unstable_by_key(|&(i, j)| (i * i + j * j, i, j));
        let side = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };
        let (x, y) = (side(self.forward.x), side(self.forward.y));
        steps
            .into_iter()
            .map(|(i, j)| Vec2::new(i as f32 * x, j as f32 * y))
            .collect()
    }

    /// Whether a footprint is clear of every structure the player knows
    /// of, built or planned.
    fn clear(&self, fp: &Footprint) -> bool {
        !self.occupied.overlaps(fp)
    }

    /// Whether a site and the `lane` cells round it are clear.
    fn roomy(&self, fp: &Footprint, lane: u32) -> bool {
        let (x0, y0) = (fp.x0.saturating_sub(lane), fp.y0.saturating_sub(lane));
        self.clear(&Footprint {
            x0,
            y0,
            w: fp.x0 + fp.w + lane - x0,
            h: fp.y0 + fp.h + lane - y0,
        })
    }
}
