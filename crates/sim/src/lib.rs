//! Headless, deterministic simulation for Stratos.
//!
//! The same seed, heightmap and command log give the same state, and the
//! same per-tick hash, on every platform and thread count. See
//! `docs/architecture.md` for the rules this crate follows.

#![forbid(unsafe_code)]

mod bastion;
pub mod brood;
mod codec;
pub mod combat;
pub mod commands;
pub mod defeat;
pub mod economy;
pub mod engineers;
pub mod events;
pub mod faction;
pub mod factories;
pub mod falls;
pub mod groups;
pub mod hash;
pub mod heightmap;
pub mod intel;
mod landforms;
mod lattice;
pub mod map;
pub mod math;
mod movement;
pub mod nav;
pub mod orders;
pub mod projectiles;
pub mod replay;
pub mod rng;
pub mod save;
pub mod sim;
mod slots;
pub mod spatial;
pub mod structure_types;
pub mod structures;
pub mod transports;
pub mod unit_types;
pub mod units;
pub mod view;
pub mod wrecks;

pub use bastion::{FACTORY_BONUS, GUN_BONUS, GridFocus, PowerGrid, SHIELD_BONUS, SHIELD_ENERGY};
pub use codec::DecodeError;
pub use combat::{Beam, Impact};
pub use commands::{Command, CommandKind, CommandLog, LateCommand};
pub use defeat::{
    DEFEAT_DELAY_TICKS, DEFEAT_WINDOW_TICKS, MatchResult, MatchState, PlayerStatus,
    destruction_tick,
};
pub use economy::{Economy, MAX_PLAYERS, PlayerEconomy, UNIT_CAP};
pub use engineers::{Active, Job, Work};
pub use faction::{Faction, Factions};
pub use factories::{FactoryGroup, FactoryGroups};
pub use falls::Fall;
pub use groups::{Board, Group, Groups, Waypoint, WaypointKind};
pub use heightmap::Heightmap;
pub use intel::{Ghost, INTEL_CELL_M, INTEL_PERIOD, Intel, RADAR_SPREAD};
pub use lattice::gun::{DEPLOY_TICKS, SITE_TRACK_M};
pub use lattice::net::{LINK_M, Obstacles, is_rail, track_crosses, track_fits};
pub use lattice::route::plan_track;
pub use lattice::view::{LineInfo, RiderInfo};
pub use lattice::{RailNode, RailView};
pub use map::{MapInfo, generate_skirmish_map};
pub use math::{Vec2, Vec3};
pub use movement::march::March;
pub use movement::trace::Hold;
pub use movement::{AIR_GAP_M, LAND_GAP_M, Overlap};
pub use nav::NavGrid;
pub use projectiles::{Projectiles, WeaponRef, WeaponSource};
pub use replay::{
    Divergence, Playback, REPLAY_MAGIC, REPLAY_VERSION, Recorder, Replay, ReplayCheck,
    SNAPSHOT_PERIOD,
};
pub use save::{
    Controller, LoadError, MapSpec, SAVE_MAGIC, SAVE_VERSION, SaveInfo, balance_fingerprint,
};
pub use sim::{PhaseTimings, Sim, Stats, TICK_RATE_HZ, TICK_SECONDS, site_footprint};
pub use structure_types::{
    STRUCTURE_CAP, STRUCTURE_TYPES, ShieldStats, StructureKind, StructureType, StructureTypeId,
};
pub use structures::{Factory, Footprint, ShieldState, StructureHandle, Structures};
pub use transports::{CarryJob, Passenger, Transport, Transports};
pub use unit_types::{
    EXPERIMENTAL_TIER, Flight, Layer, STALL_SHARE, Targets, UNIT_TYPES, UnitType, UnitTypeId,
    Weapon, WeaponKind,
};
pub use units::{Combat, EntityId, Fight, Order, Target, UnitHandle, Units, WeaponState};
pub use view::{
    Blip, BlipKey, IntelMap, OrderInfo, OwnStructureInfo, OwnUnitInfo, PlayerView, StructureInfo,
    UnitInfo, WreckInfo,
};
pub use wrecks::{WreckHandle, WreckSource, Wrecks};

// Linked only for its dependency features; see crates/workspace-hack.
use workspace_hack as _;
