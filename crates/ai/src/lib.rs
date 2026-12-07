//! AI opponents for Stratos.
//!
//! An AI player sees the match only through a [`Snapshot`]: an owned copy
//! of its [`PlayerView`](sim::PlayerView), filtered through its own intel,
//! plus public data fixed for the match. The decision function
//! [`think`] takes the snapshot and nothing else, so it cannot read hidden
//! enemy state. The [`AiDriver`] takes the snapshots, runs the thinks on
//! worker threads and puts the resulting commands in the log, stamped for
//! a later tick. See `docs/architecture.md`.

#![forbid(unsafe_code)]

pub mod balance;
mod brain;
mod driver;
mod snapshot;

pub use brain::think;
pub use driver::{AiDriver, AiPlayer, Difficulty, THINK_PERIOD, ThinkStats, Threads};
pub use snapshot::{MapData, Snapshot};

// Linked only for its dependency features; see crates/workspace-hack.
use workspace_hack as _;
