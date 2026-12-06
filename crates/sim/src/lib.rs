//! Headless, deterministic simulation for Strategos.
//!
//! The same seed, heightmap and command log give the same state, and the
//! same per-tick hash, on every platform and thread count. See
//! `docs/architecture.md` for the rules this crate follows.

#![forbid(unsafe_code)]

pub mod commands;
pub mod events;
pub mod hash;
pub mod heightmap;
pub mod math;
pub mod rng;
pub mod sim;
pub mod units;

pub use commands::{Command, CommandKind, CommandLog, LateCommand};
pub use heightmap::Heightmap;
pub use math::{Vec2, Vec3};
pub use sim::{Sim, Stats, TICK_RATE_HZ, TICK_SECONDS};
pub use units::{EntityId, UnitHandle, Units};
