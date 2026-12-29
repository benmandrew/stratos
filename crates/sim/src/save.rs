//! Saves: the full simulation state in a versioned binary file.
//!
//! A save file is:
//!
//! | bytes | content |
//! |---|---|
//! | 8 | magic, `STRGSAVE` |
//! | 4 | format version, [`SAVE_VERSION`] |
//! | 8 | [`balance_fingerprint`] of the build that wrote it |
//! | 8 | body length |
//! | n | body |
//! | 8 | checksum of the body |
//!
//! The body holds the [`SaveInfo`], the state hash at the saved tick, and
//! the state: seed, tick, map, entity counters, every storage, the economy,
//! intel (grids run-length encoded), match state, factions, events queued for
//! the next tick, and the commands still to apply. Everything is
//! little-endian at fixed width, with floats as their bit patterns.
//!
//! A generated map is stored as its [`MapSpec`] and generated again on
//! load; any other map is stored sample by sample. Derived data (the
//! navigation grid, spatial grids and flow-field cache) is rebuilt, not
//! stored. Loading checks the checksum, the type IDs and owners, the
//! state's invariants and finally the state hash, and refuses the file if
//! any check fails. A file whose balance fingerprint differs from this
//! build's is refused before its body is read, since its match would play
//! out differently.

use std::sync::{Arc, OnceLock};

use crate::codec::{
    DecodeError, Persist, Reader, Writer, checksum, persist_enum, persist_struct, rle_decode,
    rle_encode,
};
use crate::commands::{Command, CommandKind, CommandLog};
use crate::defeat::{MatchResult, MatchState, PlayerStatus};
use crate::economy::{Economy, MAX_PLAYERS, PlayerEconomy};
use crate::engineers::{Active, Job, Work};
use crate::events::{Event, EventKind, EventQueue, NewProjectile, ShotFrom};
use crate::factories::{FactoryGroup, FactoryGroups};
use crate::falls::Fall;
use crate::groups::{
    Board, Group, Groups, Hit, MAX_WAYPOINTS, NO_LOOP, NOT_ARRIVED, Reply, Route, Waypoint,
    WaypointKind,
};
use crate::heightmap::Heightmap;
use crate::intel::{Ghost, Intel, PlayerIntel, grid_digest, stencils};
use crate::map::{MapInfo, generate_skirmish_map};
use crate::math::{Vec2, Vec3};
use crate::movement::march::March;
use crate::nav::{FlowTarget, MAX_CLEARANCE, NavGrid, Path, RouteStep};
use crate::projectiles::{Projectiles, WeaponRef, WeaponSource};
use crate::sim::{MAX_AREA_RADIUS_M, Sim, Stats};
use crate::slots::{Slot, SlotTable};
use crate::structure_types::{STRUCTURE_TYPES, StructureType, StructureTypeId};
use crate::structures::{Factory, Footprint, ShieldState, StructureHandle, Structures};
use crate::transports::{CarryJob, Passenger, Transport, Transports};
use crate::unit_types::{Layer, UNIT_TYPES, UnitType, UnitTypeId};
use crate::units::{
    Combat, EntityId, Fight, MoveState, NO_ROUTE, Order, Target, UnitHandle, Units, WeaponState,
    move_flags,
};
use crate::view::BlipKey;
use crate::wrecks::{WreckHandle, WreckSource, Wrecks};

/// The first bytes of every save file.
pub const SAVE_MAGIC: [u8; 8] = *b"STRGSAVE";

/// The save format version. Files of another version are refused.
pub const SAVE_VERSION: u32 = 14;

/// The fastest turn a saved unit may have, in radians per second: more
/// than any type can reach.
const MAX_SAVED_YAW_RATE: f32 = 10.0;

/// The fastest saved shot, in metres per second, and the furthest one may
/// be above or below the datum, in metres: more than any weapon reaches. A
/// tick searches the whole of a shot's path, so a shot without limits
/// could make one tick take seconds.
const MAX_SAVED_SHOT_SPEED: f32 = 2_000.0;
const MAX_SAVED_SHOT_HEIGHT: f32 = 100_000.0;

/// The saved tick, counters and next IDs must be below these: more than
/// any match reaches, with room for the rest of the match. Phases add the
/// tick to an ID, and the highest group ID means "no group".
const MAX_SAVED_TICK: u32 = 1 << 30;
const MAX_SAVED_COUNT: u64 = 1 << 48;
const MAX_SAVED_GROUP_ID: u32 = 1 << 31;

/// Magic, version, balance fingerprint and body length.
pub(crate) const HEADER_LEN: usize = 8 + 4 + 8 + 8;

/// A fingerprint of the balance data the simulation reads: the unit and
/// structure type tables, weapons and shields included, and the economy,
/// wreck, fall, crash, defeat, intel and faction constants. Saves and
/// replays carry it, and a file written with other values is refused, since its
/// match would play out differently. Changes to the simulation's code
/// are not covered.
pub fn balance_fingerprint() -> u64 {
    static FINGERPRINT: OnceLock<u64> = OnceLock::new();
    *FINGERPRINT.get_or_init(|| fingerprint_of(&UNIT_TYPES, &STRUCTURE_TYPES))
}

/// The fingerprint of these tables with this build's constants. The
/// tables enter through their `Debug` text, so every field counts,
/// including fields added later; floats print exactly.
fn fingerprint_of(units: &[UnitType], structures: &[StructureType]) -> u64 {
    use crate::economy as e;
    let constants = [
        e::START_MASS,
        e::START_ENERGY,
        e::UPKEEP_RESTART_SECS,
        e::RECLAIM_RATE,
        e::REPAIR_RATE,
        e::REPAIR_COST,
        e::TIER_SPEEDUP,
        e::SITE_START_HEALTH,
        crate::wrecks::WRECK_MASS_FRACTION,
        crate::intel::RADAR_SPREAD,
        crate::engineers::BUILD_RANGE_M,
        crate::unit_types::GRAVITY,
        crate::falls::MIN_FALL_M,
        crate::falls::FALL_KEEP_SPEED,
        crate::falls::FALL_DRIFT,
        crate::falls::FALL_LIFT,
        crate::falls::FALL_SPIN,
        crate::falls::CRASH_RADIUS,
        crate::falls::CRASH_DAMAGE,
    ];
    let counts = [
        e::UNIT_CAP as usize,
        crate::structure_types::STRUCTURE_CAP,
        crate::defeat::DEFEAT_DELAY_TICKS as usize,
        crate::defeat::DEFEAT_WINDOW_TICKS as usize,
        crate::falls::MAX_FALL_TICKS as usize,
    ];
    let factions = [
        crate::bastion::BALANCE,
        crate::brood::BALANCE,
        crate::lattice::BALANCE,
    ];
    let text = format!("{units:?}\n{structures:?}\n{constants:?}\n{counts:?}\n{factions:?}");
    checksum(text.as_bytes())
}

/// How to generate a match's map again. A simulation that knows its
/// spec saves the spec instead of every height sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapSpec {
    /// [`generate_skirmish_map`].
    Skirmish {
        seed: u64,
        samples: u32,
        players: u8,
    },
    /// [`Heightmap::generate_test_map`], with starts and deposits of the
    /// caller's.
    TestMap { seed: u64, cols: u32, rows: u32 },
    /// [`Heightmap::flat`], with starts and deposits of the caller's.
    Flat { cols: u32, rows: u32 },
}

impl MapSpec {
    /// Generates the map.
    pub fn build(&self) -> (Heightmap, MapInfo) {
        match *self {
            Self::Skirmish {
                seed,
                samples,
                players,
            } => generate_skirmish_map(seed, samples, usize::from(players)),
            Self::TestMap { seed, cols, rows } => (
                Heightmap::generate_test_map(seed, cols, rows),
                MapInfo::default(),
            ),
            Self::Flat { cols, rows } => (Heightmap::flat(cols, rows), MapInfo::default()),
        }
    }

    /// Whether the spec is one [`build`](Self::build) accepts, so that a
    /// corrupt file cannot make it panic or allocate more than a 40 km
    /// map.
    fn is_sane(&self) -> bool {
        let side = |n: u32| (2..=4_001).contains(&n);
        match *self {
            Self::Skirmish {
                samples, players, ..
            } => side(samples) && samples >= 101 && (2..=8).contains(&players),
            Self::TestMap { cols, rows, .. } | Self::Flat { cols, rows } => {
                side(cols) && side(rows)
            }
        }
    }
}

/// Who plays a side, for the program that loads a save or replay. The
/// simulation does not read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller {
    /// A person at the client.
    Human,
    /// The client's scripted demo driver.
    Script,
    /// An AI player of a difficulty level: 0 easy, 1 normal, 2 hard.
    Ai { level: u8 },
    /// Nobody: the side gets no commands.
    None,
}

/// What a save says about the match besides its state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveInfo {
    /// A short description, such as "skirmish, 1 AI player".
    pub label: String,
    /// Who plays each side, by player number.
    pub controllers: Vec<Controller>,
    /// State of the program that wrote the file, such as counts its
    /// display keeps. The simulation stores it but neither reads nor
    /// hashes it.
    pub client: Vec<u8>,
}

/// Why a save could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    /// The file does not start with the expected magic.
    NotASave,
    /// The file is of another format version.
    Version {
        found: u32,
        expected: u32,
    },
    /// The file was written with other balance data: see
    /// [`balance_fingerprint`].
    Fingerprint {
        found: u64,
        expected: u64,
    },
    /// The file is shorter than its header says.
    Truncated,
    /// The body does not match its checksum: the file is corrupt.
    Checksum,
    /// The body could not be decoded.
    Decode(DecodeError),
    /// The map could not be rebuilt as it was.
    Map(String),
    /// The decoded state breaks the simulation's rules.
    Invalid(String),
    /// The rebuilt state hashes differently from the state that was
    /// saved.
    Hash {
        stored: u64,
        computed: u64,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cannot read the file: {e}"),
            Self::NotASave => write!(f, "not a Stratos file of the expected kind"),
            Self::Version { found, expected } => write!(
                f,
                "format version {found}, but this build reads version {expected}"
            ),
            Self::Fingerprint { found, expected } => write!(
                f,
                "written with other unit and structure tables (balance fingerprint \
                 {found:016x}, this build {expected:016x})"
            ),
            Self::Truncated => write!(f, "the file is truncated"),
            Self::Checksum => write!(f, "the file is corrupt: checksum mismatch"),
            Self::Decode(e) => write!(f, "the file is corrupt: {e}"),
            Self::Map(e) => write!(f, "the map cannot be rebuilt: {e}"),
            Self::Invalid(e) => write!(f, "the saved state is invalid: {e}"),
            Self::Hash { stored, computed } => write!(
                f,
                "the loaded state hashes to {computed:016x}, but was saved as {stored:016x}"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<DecodeError> for LoadError {
    fn from(e: DecodeError) -> Self {
        Self::Decode(e)
    }
}

impl From<std::io::Error> for LoadError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Wraps a body in a file: magic, version, balance fingerprint, length,
/// body, checksum.
pub(crate) fn frame(magic: [u8; 8], version: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + body.len() + 8);
    out.extend_from_slice(&magic);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&balance_fingerprint().to_le_bytes());
    out.extend_from_slice(&(body.len() as u64).to_le_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(&checksum(body).to_le_bytes());
    out
}

/// Checks a file's header, fingerprint and checksum, and returns its
/// body.
pub(crate) fn unframe(bytes: &[u8], magic: [u8; 8], version: u32) -> Result<&[u8], LoadError> {
    if bytes.len() < 8 || bytes[..8] != magic {
        return Err(LoadError::NotASave);
    }
    if bytes.len() < HEADER_LEN {
        return Err(LoadError::Truncated);
    }
    let found = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    if found != version {
        return Err(LoadError::Version {
            found,
            expected: version,
        });
    }
    let found = u64::from_le_bytes(bytes[12..20].try_into().expect("8 bytes"));
    if found != balance_fingerprint() {
        return Err(LoadError::Fingerprint {
            found,
            expected: balance_fingerprint(),
        });
    }
    let len = u64::from_le_bytes(bytes[20..28].try_into().expect("8 bytes"));
    let rest = &bytes[HEADER_LEN..];
    if len > rest.len() as u64 || rest.len() as u64 - len < 8 {
        return Err(LoadError::Truncated);
    }
    let len = len as usize;
    if rest.len() != len + 8 {
        return Err(LoadError::Decode(DecodeError {
            offset: HEADER_LEN + len + 8,
            what: "trailing bytes after the checksum".into(),
        }));
    }
    let body = &rest[..len];
    let sum = u64::from_le_bytes(rest[len..].try_into().expect("8 bytes"));
    if checksum(body) != sum {
        return Err(LoadError::Checksum);
    }
    Ok(body)
}

impl Sim {
    /// Records how to generate this match's map again, so that saves and
    /// replays store the spec instead of the heights. The spec must give
    /// this simulation's heightmap and map info; loading checks that it
    /// does.
    pub fn set_map_spec(&mut self, spec: MapSpec) {
        self.map_spec = Some(spec);
    }

    pub fn map_spec(&self) -> Option<MapSpec> {
        self.map_spec
    }

    /// The whole state as a save file, with `info` about the match.
    pub fn save(&self, info: &SaveInfo) -> Vec<u8> {
        let mut w = Writer::new();
        info.put(&mut w);
        w.u64(self.state_hash());
        w.u64(self.seed);
        w.u32(self.tick);
        // The map.
        self.map_spec.put(&mut w);
        w.u64(self.heightmap.digest());
        if self.map_spec.is_none() {
            let hm = &self.heightmap;
            w.u32(hm.cols());
            w.u32(hm.rows());
            let bytes: Vec<u8> = hm.heights().iter().flat_map(|h| h.to_le_bytes()).collect();
            rle_encode(&bytes, &mut w);
        }
        self.map_info.put(&mut w);
        // The state.
        w.u64(self.next_entity_id);
        self.stats.put(&mut w);
        self.units.put(&mut w);
        self.structures.put(&mut w);
        self.groups.put(&mut w);
        self.projectiles.put(&mut w);
        self.wrecks.put(&mut w);
        self.falls.put(&mut w);
        self.transports.put(&mut w);
        self.economy.put(&mut w);
        self.factory_groups.put(&mut w);
        self.intel.put(&mut w);
        self.match_state.put(&mut w);
        self.factions.put(&mut w);
        self.bastion.put(&mut w);
        self.brood.put(&mut w);
        self.lattice.put(&mut w);
        self.events.events.put(&mut w);
        // Commands still to apply; the past is not needed to go on.
        let log = self.log.as_slice();
        let start = log.partition_point(|c| c.tick < self.tick);
        log[start..].to_vec().put(&mut w);
        frame(SAVE_MAGIC, SAVE_VERSION, &w.buf)
    }

    /// Loads a save file. If `reuse` is given and has the same map, its
    /// heightmap and map info are shared instead of generated again.
    pub fn load(bytes: &[u8], reuse: Option<&Sim>) -> Result<(Sim, SaveInfo), LoadError> {
        Self::load_with(bytes, reuse, true)
    }

    /// As [`load`](Self::load); `check_hash` false skips the final hash
    /// check, as if the file had been crafted with a matching hash.
    /// Tests use it to reach validation with altered state.
    pub(crate) fn load_with(
        bytes: &[u8],
        reuse: Option<&Sim>,
        check_hash: bool,
    ) -> Result<(Sim, SaveInfo), LoadError> {
        let body = unframe(bytes, SAVE_MAGIC, SAVE_VERSION)?;
        let mut r = Reader::new(body);
        let info = SaveInfo::get(&mut r)?;
        let stored_hash = r.u64()?;
        let seed = r.u64()?;
        let tick = r.u32()?;
        let map_spec = Option::<MapSpec>::get(&mut r)?;
        let digest = r.u64()?;
        let raw = match map_spec {
            Some(_) => None,
            None => {
                let cols = r.u32()?;
                let rows = r.u32()?;
                let bytes = rle_decode(&mut r)?;
                let n = cols as usize * rows as usize;
                if cols < 2 || rows < 2 || bytes.len() != 2 * n {
                    return Err(LoadError::Map(format!(
                        "{} bytes of heights for {cols} × {rows} samples",
                        bytes.len()
                    )));
                }
                let heights = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect();
                Some(Heightmap::from_raw(cols, rows, heights))
            }
        };
        let map_info = MapInfo::get(&mut r)?;
        let (heightmap, map_info) = rebuild_map(map_spec, raw, digest, map_info, reuse)?;

        // The navigation grid is built once the structures are read and
        // checked.
        let mut sim = Sim::with_map_and_nav(seed, heightmap, map_info, NavGrid::placeholder());
        sim.map_spec = map_spec;
        sim.tick = tick;
        sim.next_entity_id = r.u64()?;
        sim.stats = Stats::get(&mut r)?;
        sim.units = Units::get(&mut r)?;
        sim.structures = Structures::get(&mut r)?;
        sim.groups = <Groups as Persist>::get(&mut r)?;
        sim.projectiles = Projectiles::get(&mut r)?;
        sim.wrecks = Wrecks::get(&mut r)?;
        sim.falls = Vec::get(&mut r)?;
        sim.transports = <Transports as Persist>::get(&mut r)?;
        sim.economy = Economy::get(&mut r)?;
        sim.factory_groups = <FactoryGroups as Persist>::get(&mut r)?;
        sim.intel = Intel::get(&mut r)?;
        sim.match_state = MatchState::get(&mut r)?;
        sim.factions = Persist::get(&mut r)?;
        sim.bastion = Persist::get(&mut r)?;
        sim.brood = Persist::get(&mut r)?;
        sim.lattice = Persist::get(&mut r)?;
        sim.events = EventQueue {
            events: Vec::get(&mut r)?,
        };
        let pending = Vec::<Command>::get(&mut r)?;
        if r.remaining() != 0 {
            return Err(r.error("bytes left over after the state").into());
        }
        if pending
            .windows(2)
            .any(|w| w[0].sort_key() > w[1].sort_key())
            || pending.first().is_some_and(|c| c.tick < tick)
        {
            return Err(LoadError::Invalid("pending commands out of order".into()));
        }
        sim.log = CommandLog { commands: pending };

        sim.validate().map_err(LoadError::Invalid)?;
        sim.validate_factions().map_err(LoadError::Invalid)?;
        let footprints = sim.structures.footprint.clone();
        sim.nav = NavGrid::with_structures(&sim.heightmap, &footprints);
        sim.validate_routes().map_err(LoadError::Invalid)?;
        sim.check_invariants().map_err(LoadError::Invalid)?;
        sim.rebuild_structure_grid();
        let u = &sim.units;
        sim.spatial.rebuild(&u.prev_pos, &u.unit_type, &u.owner);
        crate::lattice::rebuild(&mut sim);

        let computed = sim.state_hash();
        if check_hash && computed != stored_hash {
            return Err(LoadError::Hash {
                stored: stored_hash,
                computed,
            });
        }
        Ok((sim, info))
    }

    /// Checks what [`Sim::check_invariants`] assumes: every type ID
    /// known, every owner a player, footprints and the intel grid sized
    /// for the map, and slot tables that agree with their columns.
    fn validate(&self) -> Result<(), String> {
        let unit = |t: UnitTypeId| t.get().is_some();
        let structure = |t: StructureTypeId| t.get().is_some();
        let player = |p: u8| usize::from(p) < MAX_PLAYERS;
        let in_map = |p: Vec2| p.is_finite() && self.heightmap.clamp(p) == p;
        let (cols, rows) = (self.heightmap.cols() - 1, self.heightmap.rows() - 1);
        let on_map = |f: &Footprint| {
            f.w > 0
                && f.h > 0
                && u64::from(f.x0) + u64::from(f.w) <= u64::from(cols)
                && u64::from(f.y0) + u64::from(f.h) <= u64::from(rows)
        };
        let in_flight = |v: Vec3| in_map(v.xy()) && v.z.abs() <= MAX_SAVED_SHOT_HEIGHT;
        let shot_speed = |v: Vec3| v.is_finite() && v.length() <= MAX_SAVED_SHOT_SPEED;
        self.validate_counters()?;
        let u = &self.units;
        u.check_invariants()?;
        if !u.owner.iter().all(|&o| player(o)) {
            return Err("a unit has an unknown owner".into());
        }
        // Only land units follow routes; aircraft steer straight. Only
        // fixed-wing aircraft fly on past a target.
        let known = move_flags::NEED_ROUTE
            | move_flags::DIRECT
            | move_flags::CHECK_LINE
            | move_flags::WAITING
            | move_flags::LAND
            | move_flags::EXTEND
            | move_flags::FUSING;
        for (i, m) in u.mv.iter().enumerate() {
            let t = u.unit_type[i].def();
            let air = t.layer == Layer::Air;
            let air_flags = m.flags
                & !(move_flags::WAITING
                    | move_flags::LAND
                    | move_flags::EXTEND
                    | move_flags::FUSING);
            let lands = m.flags & move_flags::LAND != 0;
            let extends = m.flags & move_flags::EXTEND != 0;
            if m.flags & !known != 0
                || (air && (air_flags != 0 || m.route != NO_ROUTE))
                || (!air && lands)
                || (extends && t.wing().is_none())
                || self.groups.get(m.group).is_some_and(|g| g.layer != t.layer)
            {
                return Err(format!("row {i} has move state {m:?}"));
            }
            // Flight state within what the type can do, so the next tick
            // steps no further than the spatial grid allows. Crowds push
            // land units faster than their own speed, up to the land step.
            let v = u.vel[i];
            let fastest = if air {
                t.max_speed + 1.0
            } else {
                crate::spatial::max_step(Layer::Land) / crate::TICK_SECONDS + 1.0
            };
            if !v.is_finite()
                || v.xy().length() > fastest
                || (air && v.z.abs() > crate::movement::flight::CLIMB_RATE)
                || !u.yaw_rate[i].is_finite()
                || u.yaw_rate[i].abs() > MAX_SAVED_YAW_RATE
                || !u.heading[i].is_finite()
                || u.heading[i].abs() > std::f32::consts::PI + 1e-3
            {
                return Err(format!(
                    "row {i} flies at {v:?}, heading {}, turning {}",
                    u.heading[i], u.yaw_rate[i]
                ));
            }
        }
        for w in &u.work {
            if w.goal.is_some_and(|g| !in_map(g)) {
                return Err(format!("an engineer heads for {:?}", w.goal));
            }
            for j in &w.jobs {
                let ok = match *j {
                    Job::Build { stype, footprint } => structure(stype) && on_map(&footprint),
                    Job::AreaReclaim { centre, radius, .. } => {
                        in_map(centre) && (0.0..=MAX_AREA_RADIUS_M).contains(&radius)
                    }
                    Job::PatrolReclaim { a, b, .. } => in_map(a) && in_map(b),
                    Job::Repair(_) | Job::Reclaim(_) => true,
                };
                if !ok {
                    return Err(format!("an engineer has job {j:?}"));
                }
            }
        }
        // Every ID was issued before the counter reached its value.
        let ids =
            u.id.iter()
                .chain(&self.structures.id)
                .chain(&self.wrecks.id)
                .chain(self.falls.iter().map(|f| &f.id))
                .chain(
                    self.transports
                        .list
                        .iter()
                        .flat_map(|e| e.cargo.iter().map(|p| &p.id)),
                )
                .chain(self.lattice.riders().map(|(_, p)| &p.id));
        if ids
            .chain(&self.projectiles.id)
            .any(|id| id.0 >= self.next_entity_id)
        {
            return Err(format!("an entity ID is past {}", self.next_entity_id));
        }
        let s = &self.structures;
        s.slots.check(&s.slot)?;
        let lens = [
            s.owner.len(),
            s.footprint.len(),
            s.stype.len(),
            s.z.len(),
            s.health.len(),
            s.build.len(),
            s.upgrade.len(),
            s.factory.len(),
            s.combat.len(),
            s.shield.len(),
        ];
        if lens.iter().any(|&l| l != s.len()) {
            return Err(format!("structure column lengths {lens:?} differ"));
        }
        for j in 0..s.len() {
            if !structure(s.stype[j]) || !player(s.owner[j]) || !on_map(&s.footprint[j]) {
                return Err(format!("structure {j} is not valid"));
            }
            let f = &s.factory[j];
            if f.current.is_some_and(|t| !unit(t))
                || !(0.0..=1.0).contains(&f.progress)
                || f.rally.is_some_and(|r| !in_map(r))
            {
                return Err(format!("factory {j} is not valid: {f:?}"));
            }
        }
        // Structures may not overlap: the navigation grid holds one flag
        // per cell.
        let mut fps = s.footprint.clone();
        fps.sort_unstable_by_key(|f| (f.y0, f.x0));
        for (i, a) in fps.iter().enumerate() {
            if fps[i + 1..].iter().any(|b| a.overlaps(b)) {
                return Err(format!("structures overlap at {a:?}"));
            }
        }
        for g in &self.factory_groups.list {
            if !player(g.owner) || !g.queue.iter().all(|&t| unit(t)) {
                return Err(format!("factory group {} is not valid", g.id));
            }
        }
        let gs = &self.groups;
        if gs.list.windows(2).any(|w| w[0].id >= w[1].id)
            || gs.list.last().is_some_and(|g| g.id >= gs.next_id)
        {
            return Err("groups are not sorted by issued ID".into());
        }
        // A group moves at its slowest member's top speed. A faster one
        // would step its units further than the spatial grid allows.
        let paced = |g: &Group| {
            UNIT_TYPES
                .iter()
                .any(|t| t.layer == g.layer && t.max_speed == g.speed)
        };
        for g in &gs.list {
            let board = match g.board {
                Some(Board::Ferry(p)) => in_map(p),
                _ => true,
            };
            if !player(g.owner) || !in_map(g.goal) || !g.heading.is_finite() || !paced(g) || !board
            {
                return Err(format!("group {} is not valid", g.id));
            }
            let n = g.plan.len();
            let points = n <= MAX_WAYPOINTS + 1
                && g.plan
                    .iter()
                    .all(|w| in_map(w.pos) && w.facing.is_none_or(f32::is_finite));
            let indices = if n == 0 {
                g.current == 0 && g.loop_start == NO_LOOP
            } else {
                usize::from(g.current) < n
                    && (g.loop_start == NO_LOOP || usize::from(g.loop_start) < n)
            };
            let hit = |h: &Hit| h.from.is_finite() && h.tick <= self.tick;
            let orders = (g.arrived == NOT_ARRIVED || g.arrived <= self.tick)
                && g.hit.as_ref().is_none_or(hit)
                && g.reply.as_ref().is_none_or(|r| hit(&r.hit))
                && !(g.guard.is_some() && (g.attack.is_some() || n > 0));
            if !(points && indices && orders) {
                return Err(format!("group {} has an unusable plan or order", g.id));
            }
        }
        let p = &self.projectiles;
        let lens = [
            p.owner.len(),
            p.weapon.len(),
            p.origin.len(),
            p.vel.len(),
            p.pos.len(),
            p.prev_pos.len(),
            p.age.len(),
            p.target.len(),
            p.shooter.len(),
        ];
        if lens.iter().any(|&l| l != p.len()) {
            return Err(format!("projectile column lengths {lens:?} differ"));
        }
        if !p.weapon.iter().all(|w| w.get().is_some()) || !p.owner.iter().all(|&o| player(o)) {
            return Err("a projectile has an unknown weapon or owner".into());
        }
        for i in 0..p.len() {
            if ![p.origin[i], p.pos[i], p.prev_pos[i]]
                .into_iter()
                .all(in_flight)
                || !shot_speed(p.vel[i])
            {
                return Err(format!("projectile {i} is not on a path over the map"));
            }
        }
        let w = &self.wrecks;
        let lens = [
            w.slot.len(),
            w.pos.len(),
            w.heading.len(),
            w.source.len(),
            w.mass.len(),
        ];
        if lens.iter().any(|&l| l != w.len()) {
            return Err(format!("wreck column lengths {lens:?} differ"));
        }
        w.slots.check(&w.slot)?;
        if !w.source.iter().all(|s| s.max_mass().is_some()) {
            return Err("a wreck has an unknown source".into());
        }
        for f in &self.falls {
            f.check()?;
            let on_map = |p: Vec3| in_map(p.xy()) && p.is_finite();
            if !player(f.owner)
                || !on_map(f.start)
                || !on_map(f.land)
                || f.tick >= self.tick
                || f.land_tick < self.tick
            {
                return Err(format!("a fall is not valid: {f:?}"));
            }
        }
        let fresh = Intel::new(self.heightmap.extent());
        let i = &self.intel;
        if (i.cols, i.rows, i.players.len()) != (fresh.cols, fresh.rows, MAX_PLAYERS) {
            return Err("the intel grid does not fit the map".into());
        }
        for (k, pi) in i.players.iter().enumerate() {
            if !pi.cells.is_empty() && grid_digest(&pi.cells, i.cols) != pi.digest(i.cols) {
                return Err(format!("player {k}'s intel grid does not match its digest"));
            }
            for g in &pi.ghosts {
                if !structure(g.stype) || !player(g.owner) {
                    return Err(format!("player {k} remembers {g:?}"));
                }
            }
        }
        for e in &self.events.events {
            let ok = match &e.kind {
                EventKind::Spawn {
                    owner,
                    unit_type,
                    pos,
                    rally,
                } => {
                    player(*owner) && unit(*unit_type) && in_map(*pos) && rally.is_none_or(&in_map)
                }
                EventKind::SpawnProjectile(p) => {
                    player(p.owner)
                        && p.weapon.get().is_some()
                        && in_flight(p.origin)
                        && shot_speed(p.vel)
                }
                EventKind::PlaceStructure {
                    owner,
                    stype,
                    footprint,
                    ..
                } => player(*owner) && structure(*stype) && on_map(footprint),
                EventKind::Damage { by, .. } | EventKind::DamageStructure { by, .. } => {
                    by.from.is_finite()
                }
                _ => true,
            };
            if !ok {
                return Err(format!("a queued event is not valid: {e:?}"));
            }
        }
        Ok(())
    }

    /// Checks that the tick, totals and next IDs are small enough to count
    /// on from, and that nothing was removed more often than added.
    /// [`Sim::check_invariants`] subtracts these.
    fn validate_counters(&self) -> Result<(), String> {
        let Stats {
            spawned,
            died,
            structures_placed,
            structures_removed,
            structures_destroyed,
            wrecks_created,
            wrecks_removed,
            produced,
            shots,
            shots_done,
            lost,
        } = self.stats;
        let counts = [
            self.next_entity_id,
            spawned,
            structures_placed,
            structures_destroyed,
            wrecks_created,
            produced,
            shots,
        ];
        if counts.iter().chain(&lost).any(|&c| c >= MAX_SAVED_COUNT)
            || died > spawned
            || structures_removed > structures_placed
            || wrecks_removed > wrecks_created
            || shots_done > shots
        {
            return Err(format!("the totals are not valid: {:?}", self.stats));
        }
        let next = self.groups.next_id.max(self.factory_groups.next_id);
        if next >= MAX_SAVED_GROUP_ID {
            return Err(format!("the next group ID is {next}"));
        }
        if self.tick >= MAX_SAVED_TICK {
            return Err(format!("the tick is {}", self.tick));
        }
        Ok(())
    }
}

impl Sim {
    /// Checks every stored route against the navigation grid: a land
    /// clearance class, sectors on the grid, and steps the planner could
    /// have made. Flow fields index sectors and cells by them.
    fn validate_routes(&self) -> Result<(), String> {
        for g in &self.groups.list {
            if let Some(m) = &g.march
                && (!m.anchor.is_finite()
                    || self.heightmap.clamp(m.anchor) != m.anchor
                    || !m.is_sane(g, &self.nav))
            {
                return Err(format!("group {} has an unusable march {m:?}", g.id));
            }
            for r in &g.routes {
                let ok = (1..=MAX_CLEARANCE).contains(&r.class)
                    && r.sector < self.nav.sector_count()
                    && r.path.as_ref().is_none_or(|p| {
                        p.goal.is_finite()
                            && self.heightmap.clamp(p.goal) == p.goal
                            && p.steps.iter().all(|s| self.nav.step_is_valid(s))
                    });
                if !ok {
                    return Err(format!("group {} has an unusable route {r:?}", g.id));
                }
            }
        }
        Ok(())
    }
}

/// The map of a save: generated from its spec, shared with `reuse`, or
/// as stored. Its digest must match the saved one.
fn rebuild_map(
    spec: Option<MapSpec>,
    raw: Option<Heightmap>,
    digest: u64,
    info: MapInfo,
    reuse: Option<&Sim>,
) -> Result<(Arc<Heightmap>, Arc<MapInfo>), LoadError> {
    if let Some(r) = reuse
        && r.heightmap.digest() == digest
        && *r.map_info == info
    {
        return Ok((Arc::clone(&r.heightmap), Arc::clone(&r.map_info)));
    }
    let (heightmap, built_info) = match (spec, raw) {
        (Some(spec), _) => {
            if !spec.is_sane() {
                return Err(LoadError::Map(format!("unusable map spec {spec:?}")));
            }
            let (h, i) = spec.build();
            // Only skirmish maps generate their starts and deposits; the
            // others take them from the save.
            let generated = matches!(spec, MapSpec::Skirmish { .. });
            (h, generated.then_some(i))
        }
        (None, Some(h)) => (h, None),
        (None, None) => unreachable!("a save holds a spec or the heights"),
    };
    if heightmap.digest() != digest {
        return Err(LoadError::Map(format!(
            "the heightmap digests to {:016x}, but was saved as {digest:016x}",
            heightmap.digest()
        )));
    }
    if built_info.is_some_and(|b| b != info) {
        return Err(LoadError::Map(
            "the generated starts and deposits differ from the saved ones".into(),
        ));
    }
    Ok((Arc::new(heightmap), Arc::new(info)))
}

// ---- Encodings -----------------------------------------------------------

persist_enum!(MapSpec {
    0 => Skirmish { seed: a, samples: b, players: c },
    1 => TestMap { seed: a, cols: b, rows: c },
    2 => Flat { cols: a, rows: b },
});
persist_enum!(Controller {
    0 => Human {},
    1 => Script {},
    2 => Ai { level: a },
    3 => None {},
});
persist_struct!(SaveInfo {
    label,
    controllers,
    client
});
persist_struct!(MapInfo { starts, deposits });

persist_struct!(Vec2 { x, y });
persist_struct!(Vec3 { x, y, z });
persist_struct!(EntityId { 0 });
persist_struct!(UnitTypeId { 0 });
persist_struct!(StructureTypeId { 0 });
persist_struct!(UnitHandle { index, generation });
persist_struct!(StructureHandle { index, generation });
persist_struct!(WreckHandle { index, generation });
persist_struct!(BlipKey { 0 });
persist_struct!(Footprint { x0, y0, w, h });
persist_enum!(Layer {
    0 => Land {},
    1 => Air {},
});
persist_enum!(Target {
    0 => Unit { 0: a },
    1 => Structure { 0: a },
});
persist_enum!(Order {
    0 => Move {},
    1 => AttackMove {},
    2 => Attack { 0: a },
    3 => Guard { 0: a },
});

persist_struct!(Stats {
    spawned,
    died,
    structures_placed,
    structures_removed,
    structures_destroyed,
    wrecks_created,
    wrecks_removed,
    produced,
    shots,
    shots_done,
    lost,
});

persist_struct!(Slot { generation, dense });
persist_struct!(SlotTable { slots, free });

persist_struct!(MoveState {
    group,
    route,
    step,
    flags,
    stuck
});
persist_struct!(WeaponState {
    target,
    reload,
    beam
});
persist_struct!(Combat { weapons, engaged });
persist_struct!(Fight { target, from });
persist_enum!(Job {
    0 => Build { stype: a, footprint: b },
    1 => Repair { 0: a },
    2 => Reclaim { 0: a },
    3 => AreaReclaim { centre: a, radius: b, current: c },
    4 => PatrolReclaim { a: a, b: b, outbound: c, current: d },
});
persist_enum!(Active {
    0 => None {},
    1 => Build { 0: a },
    2 => Repair { 0: a },
    3 => Reclaim { 0: a },
});
persist_struct!(Work {
    jobs,
    active,
    goal,
    tries
});
persist_struct!(Units {
    id,
    slot,
    pos,
    prev_pos,
    heading,
    vel,
    yaw_rate,
    target,
    dest,
    owner,
    unit_type,
    mv,
    health,
    order,
    combat,
    fight,
    work,
    shield,
    slots,
});

persist_struct!(Factory {
    group,
    current,
    progress,
    rally,
    upgrade_pending,
});
persist_struct!(ShieldState { hp, down });
persist_struct!(Structures {
    id,
    slot,
    owner,
    footprint,
    stype,
    z,
    health,
    build,
    upgrade,
    factory,
    combat,
    shield,
    slots,
});

persist_enum!(FlowTarget {
    0 => Span { edge: a, lo: b, hi: c },
    1 => Cell { 0: a },
});
persist_struct!(RouteStep { sector, target });
persist_struct!(Path { goal, steps });
persist_struct!(Route {
    class,
    sector,
    region,
    path
});
persist_enum!(WaypointKind {
    0 => Move {},
    1 => AttackMove {},
    2 => Patrol {},
});
persist_struct!(Waypoint { pos, kind, facing });
persist_struct!(Hit {
    attacker,
    from,
    tick
});
persist_struct!(Reply { hit, until });
persist_struct!(Group {
    id,
    owner,
    layer,
    goal,
    heading,
    speed,
    attack,
    routes,
    plan,
    current,
    loop_start,
    arrived,
    guard,
    hit,
    reply,
    board,
    fuse,
    march,
});
persist_struct!(March {
    anchor,
    heading,
    pace,
    contact,
    half_width,
    class,
    lead
});
persist_enum!(Board {
    0 => Transport { 0: a },
    1 => Ferry { 0: a },
    2 => Rail {},
});
persist_struct!(Groups { list, next_id });
persist_struct!(Passenger {
    id,
    handle,
    unit_type,
    health
});
persist_enum!(CarryJob {
    0 => Load { at: a, group: b },
    1 => Unload { at: a },
    2 => Ferry { pickup: a, dropoff: b, offset: c, outbound: d },
});
persist_struct!(Transport {
    id,
    unit,
    owner,
    cargo,
    jobs,
    group,
    since
});
persist_struct!(Transports { list });

persist_enum!(WeaponSource {
    0 => Unit { 0: a },
    1 => Structure { 0: a },
});
persist_struct!(WeaponRef { source, slot });
persist_struct!(Projectiles {
    id,
    owner,
    weapon,
    origin,
    vel,
    pos,
    prev_pos,
    age,
    target,
    shooter,
});

persist_enum!(WreckSource {
    0 => Unit { 0: a },
    1 => Structure { 0: a },
});
persist_struct!(Wrecks {
    id,
    slot,
    pos,
    heading,
    source,
    mass,
    slots
});

persist_struct!(Fall {
    id,
    owner,
    unit_type,
    tick,
    start,
    vel,
    heading,
    spin,
    land_time,
    land_tick,
    land,
});

persist_struct!(PlayerEconomy {
    mass,
    energy,
    mass_capacity,
    energy_capacity,
    mass_income,
    energy_income,
    mass_demand,
    energy_demand,
    mass_expense,
    energy_expense,
    efficiency,
    energy_upkeep,
    upkeep_paid,
    units,
    structures,
});
persist_struct!(Economy {
    players,
    multiplier
});
persist_struct!(FactoryGroup {
    id,
    owner,
    queue,
    repeat,
    auto_fuse
});
persist_struct!(FactoryGroups { list, next_id });

persist_struct!(Ghost {
    id,
    structure,
    owner,
    stype,
    footprint,
    z,
    health,
    build,
});

impl Persist for PlayerIntel {
    fn put(&self, w: &mut Writer) {
        rle_encode(&self.cells, w);
        self.ghosts.put(w);
        w.u64(self.digest.get().copied().unwrap_or(0));
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            cells: rle_decode(r)?,
            ghosts: Persist::get(r)?,
            digest: OnceLock::from(r.u64()?),
        })
    }
}

impl Persist for Intel {
    fn put(&self, w: &mut Writer) {
        w.u32(self.cols);
        w.u32(self.rows);
        for p in &self.players {
            // Taken now if nothing has asked for it, as a player writes it
            // without knowing the width of its grid.
            p.digest(self.cols);
        }
        self.players.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let cols = r.u32()?;
        let rows = r.u32()?;
        let players: Vec<PlayerIntel> = Persist::get(r)?;
        Ok(Self {
            cols,
            rows,
            sources: vec![Vec::new(); players.len()],
            stencils: stencils(),
            players,
        })
    }
}

persist_struct!(PlayerStatus {
    commanders,
    in_match,
    defeated
});
persist_struct!(MatchResult { tick, winner });
persist_struct!(MatchState { players, result });

persist_struct!(NewProjectile {
    owner,
    weapon,
    origin,
    vel,
    target,
    shooter
});
persist_struct!(ShotFrom { attacker, from });
persist_enum!(EventKind {
    0 => Spawn { owner: a, unit_type: b, pos: c, rally: d },
    1 => Death { unit: a },
    2 => Damage { unit: a, amount: b, by: c },
    3 => SpawnProjectile { 0: a },
    4 => PlaceStructure { owner: a, stype: b, footprint: c, complete: d, engineer: e },
    5 => RemoveStructure { structure: a, refund: b },
    6 => DamageStructure { structure: a, amount: b, by: c },
    7 => DestroyStructure { structure: a },
    8 => DamageShield { structure: a, amount: b },
    9 => RemoveWreck { wreck: a },
    10 => Crash { unit: a, amount: b },
    11 => Assemble { structure: a },
});
persist_struct!(Event {
    target,
    source,
    seq,
    kind
});

persist_enum!(CommandKind {
    0 => Move { units: a, target: b },
    1 => AttackMove { units: a, target: b },
    2 => Attack { units: a, target: b },
    3 => Stop { units: a },
    4 => Build { units: a, structure_type: b, pos: c, queue: d },
    5 => Repair { units: a, target: b, queue: c },
    6 => Reclaim { units: a, wreck: b, queue: c },
    7 => AreaReclaim { units: a, centre: b, radius: c, queue: d },
    8 => PatrolReclaim { units: a, to: b, queue: c },
    9 => QueueUnits { factories: a, unit_type: b, count: c },
    10 => DequeueUnits { factories: a, unit_type: b, count: c },
    11 => SetRepeat { factories: a, repeat: b },
    12 => GroupFactories { factories: a },
    13 => JoinGroup { factories: a, group_of: b },
    14 => LeaveGroup { factories: a },
    15 => SetRally { structures: a, pos: b },
    16 => Upgrade { structures: a },
    17 => Cancel { structures: a },
    18 => DebugStructure { structure_type: a, pos: b },
    19 => DebugSpawn { pos: a, unit_type: b },
    20 => DebugKill { units: a },
    21 => DebugPlaceStructure { pos: a, size: b },
    22 => DebugRemoveStructure { structures: a },
    23 => AttackBlip { units: a, blip: b },
    24 => Waypoint { units: a, target: b, kind: c, queue: d, facing: e },
    25 => Guard { units: a, target: b },
    26 => Load { units: a, transport: b, queue: c },
    27 => Unload { transports: a, pos: b, queue: c },
    28 => Ferry { transports: a, pickup: b, dropoff: c },
    29 => SendToFerry { units: a, transport: b },
    31 => SetGridFocus { focus: a },
    34 => Fuse { units: a },
    35 => SetAutoFuse { factories: a, tier: b },
    // Lattice: 40 to 49.
    40 => March { units: a, target: b, kind: c, queue: d, facing: e },
});
persist_struct!(Command {
    tick,
    player,
    seq,
    kind
});

/// Encodes commands, for replays.
pub(crate) fn put_commands(cmds: &[Command], w: &mut Writer) {
    w.len(cmds.len());
    for c in cmds {
        c.put(w);
    }
}

pub(crate) fn get_commands(r: &mut Reader<'_>) -> Result<Vec<Command>, DecodeError> {
    Vec::<Command>::get(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faction::Faction;
    use crate::sim::TICK_RATE_HZ;

    const SPEC: MapSpec = MapSpec::Skirmish {
        seed: 11,
        samples: 201,
        players: 2,
    };

    /// A small match with fighting, building and a commander that dies:
    /// two commanders, an army each that meets in the middle, and some
    /// structures.
    fn small_match(ticks: u32) -> Sim {
        let (map, info) = SPEC.build();
        let mut sim = Sim::new_match(11, Arc::new(map), Arc::new(info), 2);
        sim.set_map_spec(SPEC);
        sim.set_income_multiplier(1, 1.5);
        let starts = sim.map_info().starts.clone();
        let mut seq = 0;
        let mut push = |sim: &mut Sim, tick: u32, player: u8, kind: CommandKind| {
            seq += 1;
            sim.insert_command(Command {
                tick,
                player,
                seq,
                kind,
            })
            .unwrap();
        };
        let mid = sim.heightmap().extent() * 0.5;
        for (p, &s) in starts.iter().enumerate() {
            let p = p as u8;
            for k in 0..12 {
                let t = [
                    UnitTypeId::LIGHT_TANK,
                    UnitTypeId::LIGHT_ARTILLERY,
                    UnitTypeId::GUNSHIP,
                ][k % 3];
                let pos = (s + mid) * 0.5 + Vec2::new(k as f32 * 8.0 - 48.0, 0.0);
                push(
                    &mut sim,
                    1,
                    p,
                    CommandKind::DebugSpawn { pos, unit_type: t },
                );
            }
            push(
                &mut sim,
                2,
                p,
                CommandKind::DebugStructure {
                    structure_type: StructureTypeId::LAND_FACTORY_T1,
                    pos: s + Vec2::new(0.0, 160.0),
                },
            );
        }
        for p in 0..2u8 {
            // Units are spawned in order, after the two commanders.
            let units = (0..12)
                .map(|k| UnitHandle {
                    index: 2 + u32::from(p) * 12 + k,
                    generation: 0,
                })
                .collect();
            push(
                &mut sim,
                5,
                p,
                CommandKind::AttackMove { units, target: mid },
            );
        }
        for _ in 0..ticks {
            sim.tick();
        }
        sim
    }

    /// [`small_match`] with an economy: each commander builds a generator
    /// and storage, and each factory repeats a queue of engineers that
    /// gather at a rally point.
    fn economy_match(ticks: u32) -> Sim {
        let mut sim = small_match(3);
        let starts = sim.map_info().starts.clone();
        for p in 0..2u8 {
            let s = starts[usize::from(p)];
            let units = vec![UnitHandle {
                index: u32::from(p),
                generation: 0,
            }];
            let factories = vec![StructureHandle {
                index: u32::from(p),
                generation: 0,
            }];
            let kinds = [
                CommandKind::Build {
                    units: units.clone(),
                    structure_type: StructureTypeId::ENERGY_GENERATOR_T1,
                    pos: s + Vec2::new(80.0, 0.0),
                    queue: false,
                },
                CommandKind::Build {
                    units,
                    structure_type: StructureTypeId::MASS_STORAGE,
                    pos: s + Vec2::new(-80.0, 0.0),
                    queue: true,
                },
                CommandKind::QueueUnits {
                    factories: factories.clone(),
                    unit_type: UnitTypeId::ENGINEER_T1,
                    count: 2,
                },
                CommandKind::SetRepeat {
                    factories: factories.clone(),
                    repeat: true,
                },
                CommandKind::SetRally {
                    structures: factories,
                    pos: s + Vec2::new(0.0, 260.0),
                },
            ];
            for (k, kind) in kinds.into_iter().enumerate() {
                sim.insert_command(Command {
                    tick: 4,
                    player: p,
                    seq: 1_000 + k as u32,
                    kind,
                })
                .unwrap();
            }
        }
        for _ in 3..ticks {
            sim.tick();
        }
        sim
    }

    /// A transport loading four tanks to fly them off, and another
    /// ferrying three, on a flat map, after `ticks` ticks.
    fn transport_match(ticks: u32) -> Sim {
        let mut sim = Sim::new(9, Arc::new(Heightmap::flat(201, 201)));
        let mut seq = 0;
        let mut push = |sim: &mut Sim, kind: CommandKind| {
            seq += 1;
            let tick = sim.current_tick();
            sim.insert_command(Command {
                tick,
                player: 0,
                seq,
                kind,
            })
            .unwrap();
        };
        let h = |index: u32| UnitHandle {
            index,
            generation: 0,
        };
        for k in 0..9 {
            let unit_type = if k == 0 || k == 5 {
                UnitTypeId::TRANSPORT
            } else {
                UnitTypeId::LIGHT_TANK
            };
            let pos = Vec2::new(300.0 + 40.0 * k as f32, 600.0 + 100.0 * (k / 5) as f32);
            push(&mut sim, CommandKind::DebugSpawn { pos, unit_type });
        }
        sim.tick();
        let kinds = [
            CommandKind::Load {
                units: (1..5).map(h).collect(),
                transport: h(0),
                queue: false,
            },
            CommandKind::Unload {
                transports: vec![h(0)],
                pos: Vec2::new(1600.0, 1500.0),
                queue: true,
            },
            CommandKind::Ferry {
                transports: vec![h(5)],
                pickup: Vec2::new(500.0, 900.0),
                dropoff: Vec2::new(1500.0, 300.0),
            },
            CommandKind::SendToFerry {
                units: (6..9).map(h).collect(),
                transport: h(5),
            },
        ];
        for kind in kinds {
            push(&mut sim, kind);
        }
        for _ in 1..ticks {
            sim.tick();
        }
        sim
    }

    #[test]
    fn transports_round_trip_mid_flight() {
        let mut a = transport_match(0);
        let mut saved = 0;
        for t in [30, 150, 300, 450, 600] {
            while a.current_tick() < t {
                a.tick();
            }
            saved += usize::from(a.transports().passengers() > 0);
            let bytes = a.save(&SaveInfo::default());
            let (mut b, _) = Sim::load(&bytes, Some(&a)).unwrap();
            assert!(b.save(&SaveInfo::default()) == bytes);
            let mut c = a.clone();
            for _ in 0..50 {
                assert_eq!(c.tick(), b.tick());
            }
        }
        assert!(saved >= 2, "too few saves with passengers aboard");
    }

    /// A Lattice player's eight tanks riding between two hubs, and a
    /// factory on its second engineer, after `ticks` ticks.
    fn rail_match(ticks: u32) -> Sim {
        let mut sim = Sim::new(9, Arc::new(Heightmap::flat(201, 201)));
        sim.set_faction(0, Faction::Lattice);
        let mut seq = 0;
        let mut push = |sim: &mut Sim, kind: CommandKind| {
            seq += 1;
            let tick = sim.current_tick();
            sim.insert_command(Command {
                tick,
                player: 0,
                seq,
                kind,
            })
            .unwrap();
        };
        let place = |structure_type, x: f32| CommandKind::DebugStructure {
            structure_type,
            pos: Vec2::new(x, 1_005.0),
        };
        push(
            &mut sim,
            place(StructureTypeId::LATTICE_LAND_FACTORY_T1, 160.0),
        );
        push(&mut sim, place(StructureTypeId::LATTICE_HUB, 400.0));
        push(&mut sim, place(StructureTypeId::LATTICE_HUB, 1_800.0));
        for k in 1..8 {
            let x = 400.0 + 175.0 * k as f32;
            push(&mut sim, place(StructureTypeId::LATTICE_JUNCTION, x));
        }
        for k in 0..8 {
            let pos = Vec2::new(340.0, 920.0 + 20.0 * k as f32);
            let unit_type = UnitTypeId::LATTICE_LINE_TANK;
            push(&mut sim, CommandKind::DebugSpawn { pos, unit_type });
        }
        let commander = CommandKind::DebugSpawn {
            pos: Vec2::new(200.0, 400.0),
            unit_type: UnitTypeId::COMMANDER,
        };
        push(&mut sim, commander);
        sim.tick();
        sim.tick();
        // Row 9: a railway gun with somewhere to go.
        let unit_type = UnitTypeId::LATTICE_RAILWAY_GUN;
        let pos = Vec2::new(1_800.0, 1_005.0);
        push(&mut sim, CommandKind::DebugSpawn { pos, unit_type });
        sim.tick();
        let gun = sim.units.handle_at(sim.units.len() - 1);
        let units = vec![gun];
        let target = Vec2::new(500.0, 1_005.0);
        push(&mut sim, CommandKind::Move { units, target });
        let units = (0..8).map(|index| UnitHandle {
            index,
            generation: 0,
        });
        let order = CommandKind::AttackMove {
            units: units.collect(),
            target: Vec2::new(1_800.0, 1_300.0),
        };
        push(&mut sim, order);
        let queue = CommandKind::QueueUnits {
            factories: vec![StructureHandle {
                index: 0,
                generation: 0,
            }],
            unit_type: UnitTypeId::LATTICE_ENGINEER_T1,
            count: 3,
        };
        push(&mut sim, queue);
        while sim.current_tick() < ticks {
            sim.tick();
        }
        sim
    }

    /// A Brood player's raiders fusing in sets beside a nest at work,
    /// after `ticks` ticks.
    fn fusing_match(ticks: u32) -> Sim {
        let mut sim = Sim::new(9, Arc::new(Heightmap::flat(201, 201)));
        sim.set_faction(0, Faction::Brood);
        let push = |sim: &mut Sim, seq: u32, kind: CommandKind| {
            let tick = sim.current_tick();
            sim.insert_command(Command {
                tick,
                player: 0,
                seq,
                kind,
            })
            .unwrap();
        };
        let nest = CommandKind::DebugStructure {
            structure_type: StructureTypeId::NEST,
            pos: Vec2::new(1_005.0, 1_005.0),
        };
        push(&mut sim, 0, nest);
        for k in 0..13 {
            let pos = Vec2::new(700.0 + 12.0 * k as f32, 700.0);
            let unit_type = match k {
                12 => UnitTypeId::COMMANDER,
                _ => UnitTypeId::RAIDER,
            };
            push(&mut sim, 1 + k, CommandKind::DebugSpawn { pos, unit_type });
        }
        sim.tick();
        let factories = vec![sim.structures.handle_at(0)];
        let auto = CommandKind::SetAutoFuse {
            factories: factories.clone(),
            tier: 3,
        };
        push(&mut sim, 0, auto);
        let queue = CommandKind::QueueUnits {
            factories,
            unit_type: UnitTypeId::RAIDER,
            count: 8,
        };
        push(&mut sim, 1, queue);
        let units = (0..12).map(|index| UnitHandle {
            index,
            generation: 0,
        });
        let units = units.collect();
        push(&mut sim, 2, CommandKind::Fuse { units });
        while sim.current_tick() < ticks {
            sim.tick();
        }
        assert_eq!(sim.brood.fusions.is_empty(), sim.brood.uses[0] > 0);
        sim
    }

    /// Trips and assembly lines survive a save; made-up ones are refused.
    #[test]
    fn rail_state_round_trips_and_is_checked() {
        let mut a = rail_match(0);
        while a.lattice.lines.is_empty() || a.lattice.riders().count() < 3 {
            assert!(a.current_tick() < 2_000);
            a.tick();
        }
        let bytes = a.save(&SaveInfo::default());
        let (mut b, _) = Sim::load(&bytes, Some(&a)).unwrap();
        assert!(b.save(&SaveInfo::default()) == bytes);
        let mut c = a.clone();
        for _ in 0..200 {
            assert_eq!(c.tick(), b.tick());
        }
        let refused = |f: &dyn Fn(&mut Sim)| {
            let mut c = a.clone();
            f(&mut c);
            let bytes = c.save(&SaveInfo::default());
            matches!(Sim::load(&bytes, Some(&a)), Err(LoadError::Invalid(_)))
        };
        assert!(!refused(&|_| ()));
        assert!(refused(&|s| s.lattice.trips[0].riders[0].dist = f32::NAN));
        assert!(refused(&|s| s.lattice.trips[0].riders[0].dist = 1e6));
        assert!(refused(&|s| s.lattice.trips[0].riders[0].to.x = -5.0));
        assert!(refused(&|s| {
            s.lattice.trips[0].riders[0].unit.unit_type = UnitTypeId::LATTICE_FIGHTER;
        }));
        assert!(refused(&|s| {
            let r = s.lattice.trips[0].riders[0];
            s.lattice.trips[0].riders.push(r);
        }));
        assert!(refused(&|s| {
            s.lattice.trips[0].riders.pop();
        }));
        assert!(refused(&|s| s.lattice.trips[0].plan.clear()));
        assert!(refused(&|s| s.lattice.trips[0].plan[0].pos.y = f32::NAN));
        assert!(refused(&|s| s.lattice.trips[0].id = 9_999));
        assert!(refused(&|s| s.lattice.trips[0].owner = 1));
        assert!(refused(&|s| s.lattice.uses[1] = 1));
        assert!(refused(&|s| s.lattice.guns.clear()));
        assert!(refused(&|s| s.lattice.guns[0].deployed = 51));
        assert!(refused(&|s| s.lattice.guns[0].plan[0].pos.x = f32::NAN));
        assert!(refused(&|s| s.lattice.guns[0].handle.index = 0));
        assert!(refused(&|s| {
            let g = s.lattice.guns[0].clone();
            s.lattice.guns.push(g);
        }));
        assert!(refused(&|s| s.lattice.lines[0].built = 0));
        assert!(refused(&|s| s.lattice.lines[0].factory = EntityId(1)));
        assert!(refused(&|s| s.lattice.lines[0].idle = u32::MAX));
        assert!(refused(&|s| {
            let l = s.lattice.lines[0];
            s.lattice.lines.push(l);
        }));
    }

    /// Aircraft keep their velocity, turn and run state through a save and
    /// fly on alike; a velocity or turn no type could reach, or a hovering
    /// aircraft marked as running out from a pass, is refused.
    #[test]
    fn flight_state_round_trips_and_is_checked() {
        let mut a = Sim::new(3, Arc::new(Heightmap::flat(201, 201)));
        let mut seq = 0;
        let mut push = |sim: &mut Sim, player: u8, kind: CommandKind| {
            seq += 1;
            let tick = sim.current_tick();
            sim.insert_command(Command {
                tick,
                player,
                seq,
                kind,
            })
            .unwrap();
        };
        for (player, unit_type, x) in [
            (0, UnitTypeId::INTERCEPTOR, 300.0),
            (0, UnitTypeId::GUNSHIP, 400.0),
            (1, UnitTypeId::LIGHT_BOMBER, 1_700.0),
        ] {
            let pos = Vec2::new(x, 1_000.0);
            push(&mut a, player, CommandKind::DebugSpawn { pos, unit_type });
        }
        a.tick();
        let h = |i: u32| UnitHandle {
            index: i,
            generation: 0,
        };
        let target = Vec2::new(1_000.0, 1_600.0);
        push(
            &mut a,
            0,
            CommandKind::Move {
                units: vec![h(0), h(1)],
                target,
            },
        );
        push(
            &mut a,
            1,
            CommandKind::Move {
                units: vec![h(2)],
                target,
            },
        );
        for _ in 0..25 {
            a.tick();
        }
        let u = a.units();
        assert!(
            u.yaw_rates().iter().any(|&w| w.abs() > 0.05),
            "none turning"
        );
        assert!(u.velocities().iter().all(|v| v.xy().length() > 1.0));
        let bytes = a.save(&SaveInfo::default());
        let (mut b, _) = Sim::load(&bytes, Some(&a)).unwrap();
        assert_eq!(b.units().velocities(), a.units().velocities());
        assert_eq!(b.units().yaw_rates(), a.units().yaw_rates());
        for _ in 0..100 {
            assert_eq!(a.tick(), b.tick());
        }

        let refused = |f: &dyn Fn(&mut Sim)| {
            let mut c = a.clone();
            f(&mut c);
            let bytes = c.save(&SaveInfo::default());
            matches!(Sim::load(&bytes, Some(&a)), Err(LoadError::Invalid(_)))
        };
        let fighter = |s: &Sim| {
            let u = s.units();
            (0..u.len())
                .find(|&i| u.types()[i] == UnitTypeId::INTERCEPTOR)
                .unwrap()
        };
        let hover = |s: &Sim| {
            let u = s.units();
            (0..u.len())
                .find(|&i| u.types()[i] == UnitTypeId::GUNSHIP)
                .unwrap()
        };
        assert!(!refused(&|_| ()));
        assert!(refused(&|s| {
            let i = fighter(s);
            s.units.vel[i].x = 2.0 * UnitTypeId::INTERCEPTOR.def().max_speed;
        }));
        assert!(refused(&|s| {
            let i = fighter(s);
            s.units.vel[i].y = f32::NAN;
        }));
        assert!(refused(&|s| {
            let i = fighter(s);
            s.units.yaw_rate[i] = 2.0 * MAX_SAVED_YAW_RATE;
        }));
        assert!(refused(&|s| {
            let i = fighter(s);
            s.units.vel[i].z = 2.0 * crate::movement::flight::CLIMB_RATE;
        }));
        for heading in [f32::NAN, 1e30, 4.0] {
            assert!(refused(&|s| {
                let i = hover(s);
                s.units.heading[i] = heading;
            }));
        }
        assert!(refused(&|s| {
            let i = hover(s);
            s.units.mv[i].flags |= move_flags::EXTEND;
        }));
        assert!(!refused(&|s| {
            let i = fighter(s);
            s.units.mv[i].flags |= move_flags::EXTEND;
        }));
        let fight = |x: f32| {
            Some(Fight {
                target: None,
                from: Vec2::new(x, 100.0),
            })
        };
        assert!(!refused(&|s| {
            let i = fighter(s);
            s.units.fight[i] = fight(100.0);
        }));
        for x in [f32::NAN, -1.0, 1e10] {
            let i = fighter(&a);
            assert!(refused(&|s| s.units.fight[i] = fight(x)), "{x}");
        }
        // The transport is unarmed.
        assert!(refused(&|s| {
            let i = fighter(s);
            s.units.unit_type[i] = UnitTypeId::TRANSPORT;
            s.units.vel[i] = Vec3::ZERO;
            s.units.yaw_rate[i] = 0.0;
            s.units.fight[i] = fight(100.0);
        }));
    }

    /// Found by fuzzing. Each of these loaded, and then made a tick slow,
    /// broke an invariant or overflowed.
    #[test]
    fn impossible_shots_and_counters_are_refused() {
        let mut a = small_match(0);
        while a.projectiles().is_empty() {
            assert!(a.current_tick() < 60 * TICK_RATE_HZ);
            a.tick();
        }
        let refused = |f: &dyn Fn(&mut Sim)| {
            let mut c = a.clone();
            f(&mut c);
            let bytes = c.save(&SaveInfo::default());
            matches!(Sim::load(&bytes, Some(&a)), Err(LoadError::Invalid(_)))
        };
        assert!(!refused(&|_| ()));
        for far in [f32::NAN, f32::INFINITY, -1.0, 1e10] {
            assert!(refused(&|s| s.projectiles.pos[0].x = far), "{far}");
            assert!(refused(&|s| s.projectiles.prev_pos[0].y = far), "{far}");
            assert!(refused(&|s| s.projectiles.origin[0].x = far), "{far}");
        }
        for far in [f32::NAN, -1e10, 1e10] {
            assert!(refused(&|s| s.projectiles.origin[0].z = far), "{far}");
            assert!(refused(&|s| s.projectiles.vel[0].z = far), "{far}");
        }
        assert!(refused(&|s| s.tick = u32::MAX - 1));
        assert!(refused(&|s| s.groups.next_id = u32::MAX));
        assert!(refused(&|s| s.factory_groups.next_id = u32::MAX));
        assert!(refused(&|s| s.next_entity_id = u64::MAX));
        assert!(refused(&|s| s.stats.died = s.stats.spawned + 1));
        assert!(refused(&|s| s.stats.shots_done = u64::MAX));
        assert!(refused(&|s| s.stats.lost = [u64::MAX; MAX_PLAYERS]));
    }

    /// Found by fuzzing. A stored command from a player past the last made
    /// units for it, and the next save did not load.
    #[test]
    fn commands_of_unknown_players_are_ignored() {
        let info = SaveInfo::default();
        for (player, spawned) in [(MAX_PLAYERS as u8 - 1, 1), (MAX_PLAYERS as u8, 0), (17, 0)] {
            let mut a = small_match(0);
            a.insert_command(Command {
                tick: 0,
                player,
                seq: 1000,
                kind: CommandKind::DebugSpawn {
                    pos: Vec2::new(60.0, 60.0),
                    unit_type: UnitTypeId::LIGHT_TANK,
                },
            })
            .unwrap();
            let mut plain = small_match(0);
            let (mut b, _) = Sim::load(&a.save(&info), None).unwrap();
            plain.tick();
            b.tick();
            assert_eq!(b.units().len(), plain.units().len() + spawned, "{player}");
            assert!(Sim::load(&b.save(&info), None).is_ok(), "{player}");
        }
    }

    /// Found by fuzzing. Each of these loaded, and then moved a land unit
    /// further in one tick than a save may hold.
    #[test]
    fn impossible_group_speeds_are_refused() {
        let a = small_match(60);
        let land = |g: &Group| g.layer == Layer::Land;
        let at = a.groups.list.iter().position(land).expect("a land group");
        let id = a.groups.list[at].id;
        assert!(a.units.mv.iter().any(|m| m.group == id));
        let refused = |f: &dyn Fn(&mut Group)| {
            let mut c = a.clone();
            f(&mut c.groups.list[at]);
            let bytes = c.save(&SaveInfo::default());
            matches!(Sim::load(&bytes, Some(&a)), Err(LoadError::Invalid(_)))
        };
        assert!(!refused(&|_| ()));
        for speed in [f32::NAN, f32::INFINITY, -1.0, 0.0, 1000.0] {
            assert!(refused(&|g| g.speed = speed), "{speed}");
        }
        // The pace of an air group, with land units in it.
        let air = UNIT_TYPES.iter().find(|t| t.layer == Layer::Air).unwrap();
        assert!(refused(&|g| {
            g.layer = Layer::Air;
            g.speed = air.max_speed;
        }));
    }

    fn reframe(body: &[u8]) -> Vec<u8> {
        frame(SAVE_MAGIC, SAVE_VERSION, body)
    }

    #[test]
    fn round_trip_is_exact_and_continues_alike() {
        let info = SaveInfo {
            label: "test".into(),
            controllers: vec![Controller::Human, Controller::Ai { level: 2 }],
            client: vec![7, 0, 255],
        };
        // Save mid-fight: shots in flight and the first deaths.
        let mut a = small_match(0);
        while a.current_tick() < 60 * TICK_RATE_HZ
            && (a.stats().died == 0 || a.projectiles().is_empty())
        {
            a.tick();
        }
        let st = a.stats();
        assert!(
            st.shots > 0 && st.died > 0 && !a.projectiles().is_empty(),
            "{st:?}"
        );
        assert_eq!(a.structures().len(), 2);
        let bytes = a.save(&info);
        let (mut b, back) = Sim::load(&bytes, None).unwrap();
        assert_eq!(back, info);
        assert_eq!(b.state_hash(), a.state_hash());
        assert_eq!(b.save(&info), bytes, "a loaded save saves the same bytes");
        // Sharing the map gives the same state.
        let (c, _) = Sim::load(&bytes, Some(&a)).unwrap();
        assert!(Arc::ptr_eq(&c.heightmap, &a.heightmap));
        for _ in 0..200 {
            assert_eq!(a.tick(), b.tick());
        }
    }

    #[test]
    fn raw_maps_round_trip() {
        let map = Arc::new(Heightmap::generate_test_map(3, 65, 81));
        let mut a = Sim::new(3, map);
        a.insert_command(Command {
            tick: 0,
            player: 0,
            seq: 0,
            kind: CommandKind::DebugSpawn {
                pos: Vec2::new(100.0, 100.0),
                unit_type: UnitTypeId::SCOUT,
            },
        })
        .unwrap();
        a.tick();
        let bytes = a.save(&SaveInfo::default());
        let (b, _) = Sim::load(&bytes, None).unwrap();
        assert_eq!(b.heightmap().heights(), a.heightmap().heights());
        assert_eq!(b.state_hash(), a.state_hash());
    }

    #[test]
    fn bad_files_are_refused() {
        serial(|| {
            let sim = small_match(100);
            let bytes = sim.save(&SaveInfo::default());
            let load = |b: &[u8]| Sim::load(b, Some(&sim));
            assert!(load(&bytes).is_ok());
            assert!(matches!(load(b"STRGRPLY"), Err(LoadError::NotASave)));
            assert!(matches!(load(&[]), Err(LoadError::NotASave)));
            // Truncated anywhere.
            for n in [
                8,
                12,
                19,
                20,
                27,
                28,
                29,
                bytes.len() / 2,
                bytes.len() - 9,
                bytes.len() - 1,
            ] {
                let e = load(&bytes[..n]).unwrap_err();
                assert!(matches!(e, LoadError::Truncated), "{n}: {e}");
            }
            // Another version.
            let mut v = bytes.clone();
            v[8..12].copy_from_slice(&(SAVE_VERSION + 1).to_le_bytes());
            assert!(matches!(
                load(&v),
                Err(LoadError::Version { found, expected }) if found == SAVE_VERSION + 1
                    && expected == SAVE_VERSION
            ));
            // Another balance fingerprint.
            let mut f = bytes.clone();
            f[12] ^= 1;
            assert!(matches!(
                load(&f),
                Err(LoadError::Fingerprint { found, expected }) if found == balance_fingerprint() ^ 1
                    && expected == balance_fingerprint()
            ));
            // Any flipped byte in the body or checksum.
            for k in (HEADER_LEN..bytes.len()).step_by(41) {
                let mut c = bytes.clone();
                c[k] ^= 0x5A;
                assert!(matches!(load(&c), Err(LoadError::Checksum)), "byte {k}");
            }
            // Flipped bytes behind a valid checksum are refused by decoding,
            // validation or the hash, and never panic.
            let body = &bytes[HEADER_LEN..bytes.len() - 8];
            let mut refused = 0;
            let mut tried = 0;
            for k in (0..body.len()).step_by(13) {
                let mut c = body.to_vec();
                c[k] ^= 0xFF;
                tried += 1;
                if load(&reframe(&c)).is_err() {
                    refused += 1;
                }
            }
            // Only the label, controllers, queued events and pending commands
            // lie outside the hash.
            assert!(refused * 100 >= tried * 95, "{refused} of {tried}");
            // A tampered state with a fixed-up checksum fails the hash check.
            let mut c = body.to_vec();
            let at = c.len() - 200;
            c[at] ^= 1;
            assert!(load(&reframe(&c)).is_err());
        });
    }

    /// Changes `body` in 1 to 4 places, each a flipped byte, a byte set to
    /// 0 or 255, or a small or large `u32` written over 4 bytes, so that
    /// lengths, counts, indices and tags are hit as well as values.
    fn mutate(body: &mut [u8], seed: u64) {
        let r = |k: u64| crate::rng::rand_u64(seed, 0, k, 7);
        for k in 0..1 + r(0) % 4 {
            let at = (r(4 * k + 1) % body.len() as u64) as usize;
            let v = r(4 * k + 2);
            let word = match r(4 * k + 3) % 4 {
                0 => {
                    body[at] ^= (v as u8).max(1);
                    continue;
                }
                1 => {
                    body[at] = if v & 1 == 0 { 0 } else { 0xFF };
                    continue;
                }
                2 => (v % 64) as u32,
                _ => [u32::MAX, u32::MAX / 2, 1 << 20, 1 << 31][(v % 4) as usize],
            };
            let end = (at + 4).min(body.len());
            body[at..end].copy_from_slice(&word.to_le_bytes()[..end - at]);
        }
    }

    /// Runs `f` on a pool of one thread. A tick or load started outside
    /// any pool hands each parallel step to a worker and sleeps until it
    /// returns; these tests run thousands of small ones, and the test
    /// runner already fills every core.
    fn serial<T: Send>(f: impl FnOnce() -> T + Send) -> T {
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("thread pool")
            .install(f)
    }

    /// Runs `f` and reports whether it panicked, without printing the
    /// panic.
    fn panics(f: impl FnOnce()) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err()
    }

    /// Saves to mutate: a fight at several ticks, a raw map, and an
    /// economy with engineers and factories at work. Also the fight's
    /// simulation, whose map loads may share.
    fn mutation_inputs(info: &SaveInfo) -> (Sim, Vec<Vec<u8>>) {
        let mut sim = small_match(0);
        let mut files = Vec::new();
        for t in [0, 3, 40, 150, 320] {
            while sim.current_tick() < t {
                sim.tick();
            }
            files.push(sim.save(info));
        }
        let mut raw = Sim::new(3, Arc::new(Heightmap::generate_test_map(3, 65, 81)));
        raw.tick();
        files.push(raw.save(info));
        let mut eco = economy_match(0);
        for t in [200, 700] {
            while eco.current_tick() < t {
                eco.tick();
            }
            files.push(eco.save(info));
        }
        let mut carry = transport_match(0);
        for t in [60, 200, 400] {
            while carry.current_tick() < t {
                carry.tick();
            }
            files.push(carry.save(info));
        }
        for t in [60, 300] {
            files.push(rail_match(t).save(info));
        }
        for t in [20, 100] {
            files.push(fusing_match(t).save(info));
        }
        (sim, files)
    }

    /// Mutated saves with a recomputed checksum load or are refused, and
    /// never panic, even with the hash check off, as for a file crafted
    /// with a matching hash. Those that load run on for a few ticks
    /// without panicking.
    #[test]
    fn mutated_saves_never_panic() {
        serial(|| {
            let info = SaveInfo {
                label: "mutated".into(),
                controllers: vec![Controller::Human, Controller::Ai { level: 1 }],
                client: vec![1, 2, 3, 4],
            };
            let (sim, files) = mutation_inputs(&info);
            let mut failed = Vec::new();
            let (mut loaded, mut refused) = (0, 0);
            for seed in 0..3_000u64 {
                let file = &files[(seed % files.len() as u64) as usize];
                let mut body = file[HEADER_LEN..file.len() - 8].to_vec();
                mutate(&mut body, seed);
                let crafted = reframe(&body);
                let reuse = (seed % 3 != 0).then_some(&sim);
                let mut ok = false;
                if panics(|| {
                    if let Ok((mut s, _)) = Sim::load_with(&crafted, reuse, false) {
                        ok = true;
                        for _ in 0..5 {
                            s.tick();
                        }
                        s.save(&info);
                    }
                }) {
                    failed.push(seed);
                } else if ok {
                    loaded += 1;
                } else {
                    refused += 1;
                }
            }
            assert!(failed.is_empty(), "seeds that panicked: {failed:?}");
            assert!(loaded > 100 && refused > 1_000, "{loaded} {refused}");
        });
    }

    /// Mutated replays with a recomputed checksum are refused or play,
    /// seek and run to the end without panicking.
    #[test]
    fn mutated_replays_never_panic() {
        serial(|| {
            use crate::replay::{Playback, REPLAY_MAGIC, REPLAY_VERSION, Recorder, Replay};
            let mut sim = small_match(0);
            for _ in 0..60 {
                sim.tick();
            }
            let mut rec = Recorder::new(&sim, &SaveInfo::default());
            for _ in 0..120 {
                let h = sim.tick();
                rec.record(&sim, h);
            }
            let bytes = rec.replay(&sim).to_bytes();
            let body = &bytes[HEADER_LEN..bytes.len() - 8];
            // Mutate past the starting save, which `mutated_saves_never_panic`
            // covers.
            let start_len = 4 + u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
            let mut failed = Vec::new();
            let mut played = 0;
            for seed in 0..600u64 {
                let mut b = body.to_vec();
                if seed % 4 == 0 {
                    mutate(&mut b, seed);
                } else {
                    mutate(&mut b[start_len - 4..], seed);
                }
                let crafted = frame(REPLAY_MAGIC, REPLAY_VERSION, &b);
                if panics(|| {
                    let Ok(r) = Replay::from_bytes(&crafted) else {
                        return;
                    };
                    let (start, end) = (r.start_tick, r.end_tick);
                    let Ok(mut p) = Playback::with_snapshots(r, 40) else {
                        return;
                    };
                    played += 1;
                    for _ in 0..50 {
                        p.step();
                    }
                    let _ = p.seek(start + (end - start) / 3);
                    let _ = p.seek(start);
                    p.run_to_end();
                }) {
                    failed.push(seed);
                }
            }
            assert!(failed.is_empty(), "seeds that panicked: {failed:?}");
            assert!(played > 100, "{played}");
        });
    }

    #[test]
    fn fingerprint_covers_the_tables() {
        let base = fingerprint_of(&UNIT_TYPES, &STRUCTURE_TYPES);
        assert_eq!(base, balance_fingerprint());
        let mut units = UNIT_TYPES;
        units[3].health += 1.0;
        assert_ne!(fingerprint_of(&units, &STRUCTURE_TYPES), base);
        let mut units = UNIT_TYPES;
        units[2].weapons = &[];
        assert_ne!(fingerprint_of(&units, &STRUCTURE_TYPES), base);
        let mut structures = STRUCTURE_TYPES;
        structures[22].shield.as_mut().unwrap().regen *= 2.0;
        assert_ne!(fingerprint_of(&UNIT_TYPES, &structures), base);
        let mut structures = STRUCTURE_TYPES;
        structures[1].mass_income += 0.5;
        assert_ne!(fingerprint_of(&UNIT_TYPES, &structures), base);
    }

    #[test]
    fn command_kinds_round_trip() {
        let u = vec![UnitHandle {
            index: 3,
            generation: 1,
        }];
        let s = vec![StructureHandle {
            index: 4,
            generation: 2,
        }];
        let p = Vec2::new(1.5, -2.0);
        let kinds = vec![
            CommandKind::Move {
                units: u.clone(),
                target: p,
            },
            CommandKind::Attack {
                units: u.clone(),
                target: Target::Structure(s[0]),
            },
            CommandKind::AttackBlip {
                units: u.clone(),
                blip: BlipKey(0xDEAD_BEEF_0123_4567),
            },
            CommandKind::Build {
                units: u.clone(),
                structure_type: StructureTypeId(3),
                pos: p,
                queue: true,
            },
            CommandKind::AreaReclaim {
                units: u.clone(),
                centre: p,
                radius: f32::INFINITY,
                queue: false,
            },
            CommandKind::JoinGroup {
                factories: s.clone(),
                group_of: s[0],
            },
            CommandKind::DebugSpawn {
                pos: Vec2::new(f32::NAN, 0.0),
                unit_type: UnitTypeId(250),
            },
            CommandKind::Waypoint {
                units: u.clone(),
                target: p,
                kind: WaypointKind::Patrol,
                queue: true,
                facing: Some(f32::NAN),
            },
            CommandKind::Guard {
                units: u.clone(),
                target: Target::Unit(u[0]),
            },
            CommandKind::Load {
                units: u.clone(),
                transport: u[0],
                queue: true,
            },
            CommandKind::Unload {
                transports: u.clone(),
                pos: p,
                queue: false,
            },
            CommandKind::Ferry {
                transports: u.clone(),
                pickup: p,
                dropoff: Vec2::new(f32::NAN, 3.0),
            },
            CommandKind::SendToFerry {
                units: u.clone(),
                transport: u[0],
            },
            CommandKind::SetGridFocus {
                focus: crate::bastion::GridFocus::Guns,
            },
            CommandKind::Fuse { units: u.clone() },
            CommandKind::SetAutoFuse {
                factories: s.clone(),
                tier: 3,
            },
            CommandKind::March {
                units: u.clone(),
                target: p,
                kind: WaypointKind::AttackMove,
                queue: true,
                facing: Some(0.5),
            },
            CommandKind::DebugRemoveStructure { structures: s },
        ];
        let cmds: Vec<Command> = kinds
            .into_iter()
            .enumerate()
            .map(|(k, kind)| Command {
                tick: k as u32,
                player: 1,
                seq: 0,
                kind,
            })
            .collect();
        let mut w = Writer::new();
        put_commands(&cmds, &mut w);
        let back = get_commands(&mut Reader::new(&w.buf)).unwrap();
        // NaN is not equal to itself: compare encodings.
        let mut w2 = Writer::new();
        put_commands(&back, &mut w2);
        assert_eq!(w.buf, w2.buf);
        assert_eq!(back.len(), cmds.len());
    }
}
