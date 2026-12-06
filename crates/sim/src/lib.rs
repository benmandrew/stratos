//! Headless, deterministic simulation for Strategos.
//!
//! The same seed, heightmap and command log give the same state, and the
//! same per-tick hash, on every platform and thread count. See
//! `docs/architecture.md` for the rules this crate follows.

#![forbid(unsafe_code)]

pub mod combat;
pub mod commands;
pub mod events;
pub mod groups;
pub mod hash;
pub mod heightmap;
pub mod math;
mod movement;
pub mod nav;
pub mod projectiles;
pub mod rng;
pub mod sim;
mod slots;
pub mod spatial;
pub mod structures;
pub mod unit_types;
pub mod units;
pub mod wrecks;

pub use combat::{Beam, Impact};
pub use commands::{Command, CommandKind, CommandLog, LateCommand};
pub use groups::{Group, Groups};
pub use heightmap::Heightmap;
pub use math::{Vec2, Vec3};
pub use movement::CRUISE_ALTITUDE_M;
pub use nav::NavGrid;
pub use projectiles::{Projectiles, WeaponRef};
pub use sim::{PhaseTimings, Sim, Stats, TICK_RATE_HZ, TICK_SECONDS};
pub use structures::{Footprint, StructureHandle, Structures};
pub use unit_types::{Layer, Targets, UNIT_TYPES, UnitType, UnitTypeId, Weapon, WeaponKind};
pub use units::{Combat, EntityId, Order, UnitHandle, Units, WeaponState};
pub use wrecks::{WreckHandle, Wrecks};
