//! Lattice's unit types. Empty until its roster is designed; see
//! [`Faction::roster_or_fallback`](crate::Faction::roster_or_fallback).
//!
//! The table follows the ones before it in [`UNIT_TYPES`](super::UNIT_TYPES),
//! so the type at index `k` here has the ID `FIRST + k`. Give each type
//! `faction: Some(Faction::Lattice)`, and name the IDs here as constants of
//! `UnitTypeId`.

use super::UnitType;

/// The ID of the table's first type.
#[allow(dead_code, reason = "for the roster's ID constants")]
pub(super) const FIRST: u8 = (super::BASTION.len() + super::brood::TYPES.len()) as u8;

pub(super) const TYPES: &[UnitType] = &[];
