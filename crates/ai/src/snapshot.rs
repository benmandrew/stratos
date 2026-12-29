//! What an AI player is handed: an owned, immutable copy of its view.
//!
//! [`Snapshot::capture`] reads a [`PlayerView`] and nothing else, and the
//! snapshot holds no reference into the simulation. The AI's decision
//! function takes a `&Snapshot`, so it cannot read hidden enemy state:
//! there is no path from a snapshot to the [`Sim`](sim::Sim).

use std::sync::Arc;

use sim::{
    Blip, Command, Factions, FactoryGroup, Footprint, Ghost, Heightmap, LineInfo, MapInfo,
    MatchState, NavGrid, OwnStructureInfo, OwnUnitInfo, PlayerEconomy, PlayerView, PowerGrid,
    RailView, RiderInfo, StructureHandle, StructureInfo, StructureTypeId, UnitInfo, Vec2,
    WreckInfo, site_footprint,
};

/// Public data fixed for the match: the heightmap, start positions and
/// deposits, and the terrain the navigation grid derives from the
/// heightmap. Shared by every AI player.
pub struct MapData {
    pub heightmap: Arc<Heightmap>,
    pub info: Arc<MapInfo>,
    /// Terrain flags only, from the heightmap: no structures are ever
    /// written into it.
    terrain: NavGrid,
}

impl MapData {
    pub fn new(heightmap: Arc<Heightmap>, info: Arc<MapInfo>) -> Self {
        let terrain = NavGrid::new(&heightmap);
        Self {
            heightmap,
            info,
            terrain,
        }
    }

    /// From a player's view of the match.
    pub fn from_view(view: &PlayerView) -> Self {
        Self::new(view.shared_heightmap(), view.shared_map_info())
    }

    /// The map's size in metres.
    pub fn extent(&self) -> Vec2 {
        self.heightmap.extent()
    }

    /// The footprint of a structure of a type centred on `pos`, by the
    /// rules that need only public data: on the map, on open terrain, and
    /// extractors on deposits. Structures are left to the caller.
    pub fn site(&self, stype: StructureTypeId, pos: Vec2) -> Option<Footprint> {
        site_footprint(&self.terrain, &self.heightmap, &self.info, stype, pos)
    }

    /// The terrain-only navigation grid, for planning track.
    pub fn terrain(&self) -> &NavGrid {
        &self.terrain
    }

    /// The centre of the cell nearest `p`, within [`LANDING_SEARCH`]
    /// cells, where medium land units can stand by the terrain, and from
    /// which they can walk to `with`. `None` if there is no such cell.
    pub fn landing(&self, p: Vec2, with: Vec2) -> Option<Vec2> {
        const CLASS: u8 = 2;
        let cell = self.open_cell(p, CLASS)?;
        (self.joined(p, with, CLASS)).then(|| self.terrain.cell_centre(cell))
    }

    /// Whether land units of clearance `class` can walk between the
    /// points, or the open cells nearest them, by the terrain.
    pub fn joined(&self, a: Vec2, b: Vec2, class: u8) -> bool {
        let component = |p: Vec2| {
            let cell = self.open_cell(p, class)?;
            self.terrain.component(cell, class)
        };
        let from = component(a);
        from.is_some() && from == component(b)
    }

    /// The cell nearest `p`, within [`LANDING_SEARCH`] cells, where land
    /// units of clearance `class` can stand by the terrain.
    fn open_cell(&self, p: Vec2, class: u8) -> Option<u32> {
        let nav = &self.terrain;
        let cell = nav.cell_at(self.heightmap.clamp(p));
        if nav.passable(cell, class) {
            Some(cell)
        } else {
            nav.nearest_passable(cell, class, LANDING_SEARCH)
        }
    }
}

/// Cells searched round a point for [`MapData::landing`] and
/// [`MapData::joined`].
pub const LANDING_SEARCH: u32 = 8;

/// One AI player's knowledge of the match at one tick. See the module
/// documentation.
#[derive(Clone)]
pub struct Snapshot {
    pub player: u8,
    /// The next tick to run when the snapshot was taken.
    pub tick: u32,
    /// The match seed, for the AI's own random choices.
    pub seed: u64,
    pub economy: PlayerEconomy,
    pub income_multiplier: f32,
    /// The own power grid, if the player is Bastion.
    pub power_grid: Option<PowerGrid>,
    /// The own rail network, and the units and runs of production on it;
    /// empty unless the player is Lattice.
    pub rail: RailView,
    pub riders: Vec<RiderInfo>,
    pub lines: Vec<(StructureHandle, LineInfo)>,
    /// Own units and structures, by ID.
    pub units: Vec<OwnUnitInfo>,
    pub structures: Vec<OwnStructureInfo>,
    /// Own factory groups, by ID.
    pub groups: Vec<FactoryGroup>,
    /// Enemies in vision, by ID.
    pub enemy_units: Vec<UnitInfo>,
    pub enemy_structures: Vec<StructureInfo>,
    /// Enemies on radar only.
    pub blips: Vec<Blip>,
    /// Remembered enemy structures out of vision.
    pub ghosts: Vec<Ghost>,
    /// Wrecks in vision.
    pub wrecks: Vec<WreckInfo>,
    /// Own commands that have not taken effect yet.
    pub pending: Vec<Command>,
    /// Every player's standing, which all players know.
    pub match_state: MatchState,
    /// Every player's faction, which all players know.
    pub factions: Factions,
    pub map: Arc<MapData>,
}

impl Snapshot {
    /// Copies what `view` shows.
    pub fn capture(view: &PlayerView, map: Arc<MapData>) -> Self {
        // The rows are large: sorting their IDs first moves each row once.
        let mut units: Vec<OwnUnitInfo> = view.own_unit_details().collect();
        units.sort_by_cached_key(|u| u.info.id);
        let mut structures: Vec<OwnStructureInfo> = view.own_structure_details().collect();
        structures.sort_by_cached_key(|s| s.info.id);
        let mut enemy_units: Vec<UnitInfo> = view.enemy_units().collect();
        enemy_units.sort_by_cached_key(|u| u.id);
        let mut enemy_structures: Vec<StructureInfo> = view.enemy_structures().collect();
        enemy_structures.sort_by_cached_key(|s| s.id);
        Self {
            player: view.player(),
            tick: view.tick(),
            seed: view.seed(),
            economy: view.economy().copied().unwrap_or(PlayerEconomy::START),
            income_multiplier: view.income_multiplier(),
            power_grid: view.power_grid().copied(),
            rail: view.rail(),
            riders: view.riders().collect(),
            lines: (structures.iter())
                .filter_map(|s| Some((s.info.handle, view.assembly_line(s.info.handle)?)))
                .collect(),
            units,
            structures,
            groups: view.own_factory_groups().cloned().collect(),
            enemy_units,
            enemy_structures,
            blips: view.blips(),
            ghosts: view.ghosts().copied().collect(),
            wrecks: view.wrecks().collect(),
            pending: view.pending_commands().cloned().collect(),
            match_state: view.match_state().clone(),
            factions: *view.factions(),
            map,
        }
    }
}
