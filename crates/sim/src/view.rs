//! A per-player view of the match, filtered through that player's intel,
//! for the client and the AI.
//!
//! A [`PlayerView`] hands out copies, never references into the
//! simulation's storage, so a consumer can read only what the player
//! knows: its own units and structures in full, enemies in vision with
//! their identity, enemies on radar as [`Blip`]s with a position only,
//! remembered enemy structures as [`Ghost`]s, and enemy aircraft falling
//! after their death while in vision. Enemies the player has no intel on
//! do not appear at all.
//!
//! Each blip carries a [`BlipKey`], which an attack order can name in
//! place of a handle. The key is a hash of the match seed, the viewer and
//! the entity ID, so it reveals neither the ID nor the handle, type or
//! owner, and two viewers get different keys for one entity. It stays the
//! same while the entity lives, so an order on a blip goes on when vision
//! identifies it. An own unit's attack order on an enemy out of vision
//! shows the key, not the handle.

use std::sync::Arc;

use crate::bastion::PowerGrid;
use crate::commands::Command;
use crate::defeat::MatchState;
use crate::economy::PlayerEconomy;
use crate::engineers::{Active, Job};
use crate::faction::Factions;
use crate::factories::FactoryGroup;
use crate::falls::Fall;
use crate::groups::{Board, Group, NO_LOOP, Waypoint};
use crate::heightmap::Heightmap;
use crate::intel::{Ghost, INTEL_CELL_M, flags};
use crate::map::MapInfo;
use crate::math::{Vec2, Vec3};
use crate::rng::{rand_u64, stream};
use crate::sim::Sim;
use crate::structure_types::{StructureKind, StructureTypeId};
use crate::structures::{Factory, Footprint, ShieldState, StructureHandle};
use crate::transports::{CarryJob, Passenger};
use crate::unit_types::UnitTypeId;
use crate::units::{EntityId, Order, Target, UnitHandle};
use crate::wrecks::{WreckHandle, WreckSource};

/// A unit the player owns or sees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitInfo {
    pub handle: UnitHandle,
    pub id: EntityId,
    pub owner: u8,
    pub unit_type: UnitTypeId,
    pub pos: Vec3,
    /// Position at the start of the last tick, for interpolation.
    pub prev_pos: Vec3,
    pub heading: f32,
    pub health: f32,
    /// Its personal shield; the default for types without one.
    pub shield: ShieldState,
}

/// A structure the player owns or sees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructureInfo {
    pub handle: StructureHandle,
    pub id: EntityId,
    pub owner: u8,
    pub stype: StructureTypeId,
    pub footprint: Footprint,
    /// Ground height under the structure.
    pub z: f32,
    pub health: f32,
    /// Build progress, 0 to 1.
    pub build: f32,
    /// A shield generator's bubble; the default for other structures.
    pub shield: ShieldState,
}

/// One of the player's own units, with the orders and work that only its
/// owner knows.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnUnitInfo {
    pub info: UnitInfo,
    /// Where the unit's move order takes it, if it has one.
    pub move_target: Option<Vec2>,
    pub order: OrderInfo,
    /// Whether any of its weapons has a target.
    pub engaged: bool,
    /// An engineer's jobs, front first; empty for other units.
    pub jobs: Vec<Job>,
    /// What an engineer is working on now.
    pub active: Active,
    /// The unit's group's waypoints, from the one it moves to now, if
    /// any come after it; empty otherwise.
    pub plan: Vec<Waypoint>,
    /// For a patrol, the index in `plan` the group goes back to after its
    /// last waypoint.
    pub loop_back: Option<usize>,
    /// Where the shot that hit the unit came from, while it answers it.
    /// The shooter shows in `order` once the player detects it.
    pub return_fire: Option<Vec2>,
    /// A transport's passengers, in order of boarding; empty for other
    /// units.
    pub cargo: Vec<Passenger>,
    /// A transport's carry jobs, the current one first.
    pub carry_jobs: Vec<CarryJob>,
    /// What a land unit waits to board, if anything.
    pub board: Option<Board>,
    /// How far a set the unit gathers or fuses in has come, 0 to 1: 0
    /// while it gathers. See [`crate::brood`].
    pub fusing: Option<f32>,
}

/// One of the player's own structures, with the production state that
/// only its owner knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnStructureInfo {
    pub info: StructureInfo,
    /// A factory's group, current unit, rally point and pending upgrade;
    /// [`Factory::NONE`] for other structures.
    pub factory: Factory,
    /// Upgrade progress, 0 to 1, while upgrading.
    pub upgrade: Option<f32>,
}

/// What one of the player's own units does about enemies: its
/// [`Order`], with an attack target out of the player's vision shown by
/// its blip key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OrderInfo {
    #[default]
    Move,
    AttackMove,
    /// Attack a unit in vision, or a structure in vision or remembered.
    Attack(Target),
    /// Attack an enemy the player does not see.
    AttackBlip(BlipKey),
    /// Guard one of the player's own units or structures.
    Guard(Target),
}

/// A group's waypoints from its current one, when more come after it,
/// and the index a patrol loops back to.
fn plan_of(g: &Group) -> (Vec<Waypoint>, Option<usize>) {
    if !g.has_next() {
        return (Vec::new(), None);
    }
    let cur = usize::from(g.current);
    let mut plan = g.plan[cur..].to_vec();
    let loop_back = (g.loop_start != NO_LOOP).then(|| {
        let start = usize::from(g.loop_start);
        if start <= cur {
            plan.extend_from_slice(&g.plan[start..cur]);
            0
        } else {
            start - cur
        }
    });
    (plan, loop_back)
}

/// An opaque name for an enemy on radar, for attack orders. See the
/// module documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlipKey(pub u64);

/// The key `viewer` knows the entity `id` by.
pub(crate) fn blip_key(seed: u64, viewer: u8, id: EntityId) -> BlipKey {
    BlipKey(rand_u64(seed, u32::from(viewer), id.0, stream::BLIP_KEY))
}

/// An enemy on radar but out of vision: where it is, nothing more.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blip {
    /// Names the blip in [`AttackBlip`](crate::CommandKind::AttackBlip).
    pub key: BlipKey,
    pub pos: Vec2,
    /// Position at the start of the last tick, for interpolation.
    pub prev_pos: Vec2,
}

/// A wreck in vision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WreckInfo {
    pub handle: WreckHandle,
    pub id: EntityId,
    pub pos: Vec3,
    pub heading: f32,
    pub source: WreckSource,
    pub mass: f32,
}

/// A player's visibility grid, read-only.
#[derive(Clone, Copy, Debug)]
pub struct IntelMap<'a> {
    cols: u32,
    rows: u32,
    cells: Option<&'a [u8]>,
}

impl IntelMap<'_> {
    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Side of a cell, in metres.
    pub fn cell_m(&self) -> f32 {
        INTEL_CELL_M
    }

    /// The [`flags`] of cell (`x`, `y`), row 0 to the south; zero outside
    /// the grid.
    pub fn at(&self, x: u32, y: u32) -> u8 {
        match self.cells {
            Some(c) if x < self.cols && y < self.rows => c[(y * self.cols + x) as usize],
            _ => 0,
        }
    }
}

/// What one player knows of the match. See the module documentation.
#[derive(Clone, Copy)]
pub struct PlayerView<'a> {
    pub(crate) sim: &'a Sim,
    pub(crate) player: u8,
}

impl Sim {
    /// The match as `player` knows it.
    pub fn view_for(&self, player: u8) -> PlayerView<'_> {
        PlayerView { sim: self, player }
    }
}

impl<'a> PlayerView<'a> {
    pub fn player(&self) -> u8 {
        self.player
    }

    /// The next tick to run.
    pub fn tick(&self) -> u32 {
        self.sim.current_tick()
    }

    pub fn heightmap(&self) -> &'a Heightmap {
        self.sim.heightmap()
    }

    /// Start positions and deposits, which every player knows.
    pub fn map_info(&self) -> &'a MapInfo {
        self.sim.map_info()
    }

    /// The heightmap, shared, for a consumer that outlives the view.
    pub fn shared_heightmap(&self) -> Arc<Heightmap> {
        Arc::clone(&self.sim.heightmap)
    }

    /// Start positions and deposits, shared, for a consumer that outlives
    /// the view.
    pub fn shared_map_info(&self) -> Arc<MapInfo> {
        Arc::clone(&self.sim.map_info)
    }

    /// Every player's standing and the result, which all players know.
    pub fn match_state(&self) -> &'a MatchState {
        self.sim.match_state()
    }

    /// Every player's faction, which is public.
    pub fn factions(&self) -> &'a Factions {
        self.sim.factions()
    }

    /// The player's own economy.
    pub fn economy(&self) -> Option<&'a PlayerEconomy> {
        self.sim.economy().player(self.player)
    }

    /// The player's own power grid, if it is Bastion.
    pub fn power_grid(&self) -> Option<&'a PowerGrid> {
        self.sim.power_grid(self.player)
    }

    /// The match seed, which every player knows: it generated the map.
    pub fn seed(&self) -> u64 {
        self.sim.seed()
    }

    /// The player's own income multiplier, set at match setup.
    pub fn income_multiplier(&self) -> f32 {
        self.sim.economy().income_multiplier(self.player)
    }

    /// The player's own units with their orders and work, in storage
    /// order.
    pub fn own_unit_details(&self) -> impl Iterator<Item = OwnUnitInfo> + '_ {
        let u = &self.sim.units;
        (0..u.len())
            .filter(move |&i| u.owner[i] == self.player)
            .map(move |i| {
                let group = self.sim.groups.get(u.mv[i].group);
                let (mut plan, loop_back) = group.map_or((Vec::new(), None), plan_of);
                let gun = self.sim.gun(i);
                if let Some(g) = gun {
                    plan.clone_from(&g.plan);
                }
                let carried = u.unit_type[i]
                    .def()
                    .is_transport()
                    .then(|| self.sim.transports.get(u.id[i]))
                    .flatten();
                OwnUnitInfo {
                    info: self.unit(i),
                    move_target: gun.map_or(u.target[i], |g| g.plan.first().map(|w| w.pos)),
                    order: self.order_info(u.order[i]),
                    engaged: u.combat[i].weapons.iter().any(|w| w.target.is_some()),
                    jobs: u.work[i].jobs.clone(),
                    active: u.work[i].active,
                    plan,
                    loop_back,
                    return_fire: group.and_then(|g| g.reply).map(|r| r.hit.from),
                    cargo: carried.map_or_else(Vec::new, |e| e.cargo.clone()),
                    carry_jobs: carried.map_or_else(Vec::new, |e| e.jobs.clone()),
                    board: group.and_then(|g| g.board),
                    fusing: self
                        .sim
                        .brood
                        .progress(u.mv[i].group, self.sim.current_tick()),
                }
            })
    }

    /// The player's own structures with their production state, sites
    /// included, in storage order. Debug blocks are left out.
    pub fn own_structure_details(&self) -> impl Iterator<Item = OwnStructureInfo> + '_ {
        let s = &self.sim.structures;
        (0..s.len())
            .filter(move |&j| {
                s.owner[j] == self.player && s.stype[j].def().kind != StructureKind::Block
            })
            .map(move |j| OwnStructureInfo {
                info: self.structure(j),
                factory: s.factory[j],
                upgrade: s.upgrade[j],
            })
    }

    /// The player's own factory groups, by ID.
    pub fn own_factory_groups(&self) -> impl Iterator<Item = &'a FactoryGroup> + '_ {
        self.sim
            .factory_groups()
            .as_slice()
            .iter()
            .filter(move |g| g.owner == self.player)
    }

    /// The player's own commands in the log for this tick and later,
    /// which have not taken effect yet, in log order.
    pub fn pending_commands(&self) -> impl Iterator<Item = &'a Command> + '_ {
        let log = self.sim.log().as_slice();
        let start = log.partition_point(|c| c.tick < self.sim.current_tick());
        log[start..].iter().filter(move |c| c.player == self.player)
    }

    pub fn intel(&self) -> IntelMap<'a> {
        let i = &self.sim.intel;
        IntelMap {
            cols: i.cols(),
            rows: i.rows(),
            cells: i.cells(self.player),
        }
    }

    /// Whether the player sees a point.
    pub fn sees(&self, p: Vec2) -> bool {
        self.sim.intel.flags(self.player, p) & flags::VISION != 0
    }

    /// Whether the player's radar covers a point.
    pub fn radar_covers(&self, p: Vec2) -> bool {
        self.sim.intel.flags(self.player, p) & flags::RADAR != 0
    }

    fn unit(&self, i: usize) -> UnitInfo {
        let u = &self.sim.units;
        UnitInfo {
            handle: u.handle_at(i),
            id: u.id[i],
            owner: u.owner[i],
            unit_type: u.unit_type[i],
            pos: u.pos[i],
            prev_pos: u.prev_pos[i],
            heading: u.heading[i],
            health: u.health[i],
            shield: u.shield[i],
        }
    }

    fn structure(&self, j: usize) -> StructureInfo {
        let s = &self.sim.structures;
        StructureInfo {
            handle: s.handle_at(j),
            id: s.id[j],
            owner: s.owner[j],
            stype: s.stype[j],
            footprint: s.footprint[j],
            z: s.z[j],
            health: s.health[j],
            build: s.build[j],
            shield: s.shield[j],
        }
    }

    /// An own unit's order as the player knows it.
    fn order_info(&self, order: Order) -> OrderInfo {
        let target = match order {
            Order::Move => return OrderInfo::Move,
            Order::AttackMove => return OrderInfo::AttackMove,
            Order::Guard(t) => return OrderInfo::Guard(t),
            Order::Attack(t) => t,
        };
        let (id, shown) = match target {
            Target::Unit(h) => match self.sim.units.dense_index(h) {
                Some(i) => (
                    self.sim.units.id[i],
                    self.unit_flags(i) & flags::VISION != 0,
                ),
                None => return OrderInfo::Move,
            },
            Target::Structure(h) => match self.sim.structures.dense_index(h) {
                Some(j) => {
                    let id = self.sim.structures.id[j];
                    let seen = self.structure_flags(j) & flags::VISION != 0;
                    (id, seen || self.sim.intel.remembers(self.player, id))
                }
                None => return OrderInfo::Move,
            },
        };
        if shown {
            OrderInfo::Attack(target)
        } else {
            OrderInfo::AttackBlip(self.blip_key(id))
        }
    }

    fn blip_key(&self, id: EntityId) -> BlipKey {
        blip_key(self.sim.seed(), self.player, id)
    }

    /// The intel flags over unit row `i`.
    fn unit_flags(&self, i: usize) -> u8 {
        let u = &self.sim.units;
        self.sim.intel.flags(self.player, u.pos[i].xy())
    }

    /// The intel flags over structure row `j`.
    fn structure_flags(&self, j: usize) -> u8 {
        let s = &self.sim.structures;
        self.sim.intel.footprint_flags(self.player, s.footprint[j])
    }

    /// The player's units, in storage order.
    pub fn own_units(&self) -> impl Iterator<Item = UnitInfo> + '_ {
        let u = &self.sim.units;
        (0..u.len())
            .filter(move |&i| u.owner[i] == self.player)
            .map(move |i| self.unit(i))
    }

    /// Enemy units in vision, in storage order.
    pub fn enemy_units(&self) -> impl Iterator<Item = UnitInfo> + '_ {
        let u = &self.sim.units;
        (0..u.len())
            .filter(move |&i| u.owner[i] != self.player && self.unit_flags(i) & flags::VISION != 0)
            .map(move |i| self.unit(i))
    }

    /// Own units and enemy units in vision, in storage order.
    pub fn units(&self) -> impl Iterator<Item = UnitInfo> + '_ {
        let u = &self.sim.units;
        (0..u.len())
            .filter(move |&i| u.owner[i] == self.player || self.unit_flags(i) & flags::VISION != 0)
            .map(move |i| self.unit(i))
    }

    /// The player's structures, sites included, in storage order. Debug
    /// blocks are left out.
    pub fn own_structures(&self) -> impl Iterator<Item = StructureInfo> + '_ {
        let s = &self.sim.structures;
        (0..s.len())
            .filter(move |&j| {
                s.owner[j] == self.player && s.stype[j].def().kind != StructureKind::Block
            })
            .map(move |j| self.structure(j))
    }

    /// Enemy structures in vision, in storage order.
    pub fn enemy_structures(&self) -> impl Iterator<Item = StructureInfo> + '_ {
        let s = &self.sim.structures;
        (0..s.len())
            .filter(move |&j| {
                s.owner[j] != self.player
                    && s.stype[j] != StructureTypeId::BLOCK
                    && self.structure_flags(j) & flags::VISION != 0
            })
            .map(move |j| self.structure(j))
    }

    /// Own structures and enemy structures in vision, in storage order.
    pub fn structures(&self) -> impl Iterator<Item = StructureInfo> + '_ {
        self.own_structures().chain(self.enemy_structures())
    }

    /// Enemy units on radar and out of vision, then enemy structures the
    /// same, unless the player remembers them as ghosts.
    pub fn blips(&self) -> Vec<Blip> {
        let u = &self.sim.units;
        let s = &self.sim.structures;
        let radar_only = |f: u8| f & flags::RADAR != 0 && f & flags::VISION == 0;
        let mut out: Vec<Blip> = (0..u.len())
            .filter(|&i| u.owner[i] != self.player && radar_only(self.unit_flags(i)))
            .map(|i| Blip {
                key: self.blip_key(u.id[i]),
                pos: u.pos[i].xy(),
                prev_pos: u.prev_pos[i].xy(),
            })
            .collect();
        let ghosts = self.sim.intel.ghosts(self.player);
        out.extend(
            (0..s.len())
                .filter(|&j| {
                    s.owner[j] != self.player
                        && s.stype[j] != StructureTypeId::BLOCK
                        && radar_only(self.structure_flags(j))
                        && ghosts.binary_search_by_key(&s.id[j], |g| g.id).is_err()
                })
                .map(|j| {
                    let c = s.footprint[j].centre();
                    Blip {
                        key: self.blip_key(s.id[j]),
                        pos: c,
                        prev_pos: c,
                    }
                }),
        );
        out
    }

    /// Remembered enemy structures out of vision now, as last seen. Some
    /// may since have been destroyed.
    pub fn ghosts(&self) -> impl Iterator<Item = &'a Ghost> + '_ {
        let intel = &self.sim.intel;
        intel
            .ghosts(self.player)
            .iter()
            .filter(move |g| intel.footprint_flags(self.player, g.footprint) & flags::VISION == 0)
    }

    /// Dead aircraft still falling: the player's own, and others where
    /// the player sees them now, at the end of the last tick. A fall
    /// shows its whole arc, landing included, since anyone who sees the
    /// hull can work it out from its motion and the map.
    pub fn falls(&self) -> impl Iterator<Item = Fall> + '_ {
        let last = self.sim.current_tick().saturating_sub(1);
        let map = self.sim.heightmap();
        self.sim.falls().iter().copied().filter(move |f| {
            f.owner == self.player || self.sees(f.pos_at(f.time_after(last), map).xy())
        })
    }

    /// Wrecks in vision.
    pub fn wrecks(&self) -> impl Iterator<Item = WreckInfo> + '_ {
        let w = self.sim.wrecks();
        (0..w.len())
            .filter(move |&k| self.sees(w.positions()[k].xy()))
            .map(move |k| WreckInfo {
                handle: w.handle_at(k),
                id: w.ids()[k],
                pos: w.positions()[k],
                heading: w.headings()[k],
                source: w.sources()[k],
                mass: w.mass()[k],
            })
    }
}
