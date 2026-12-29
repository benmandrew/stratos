//! Lattice's strategy. Empty until Lattice has a roster: while
//! [`Faction::roster_or_fallback`](sim::Faction::roster_or_fallback) sends
//! it to Bastion's types, it plays with Bastion's strategy too, and
//! [`plan`] is not called.

use super::Brain;

pub(super) fn plan(_b: &mut Brain) {}
