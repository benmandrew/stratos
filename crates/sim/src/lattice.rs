//! Lattice mechanics: rail, riding and assembly lines.
//!
//! A stub. The hooks below already run every tick, and the state is
//! hashed, saved and validated. The types are in `unit_types/lattice.rs` and
//! `structure_types/lattice.rs`. See `docs/factions.md` for the rules.

use crate::codec::persist_struct;
use crate::economy::MAX_PLAYERS;
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::sim::Sim;

/// Constants the mechanics depend on, for the balance fingerprint.
pub(crate) const BALANCE: &[f32] = &[];

/// The state of Lattice's mechanics.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// Per player, units carried by rail.
    pub uses: [u64; MAX_PLAYERS],
}
persist_struct!(State { uses });

impl State {
    /// Player `p`'s count for reports; see [`Sim::mechanic_uses`].
    pub fn uses(&self, p: u8) -> u64 {
        self.uses.get(usize::from(p)).copied().unwrap_or(0)
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        for &n in &self.uses {
            h.write_u64(n);
        }
    }
}

/// Checks loaded state, once types and owners are known to be valid.
pub(crate) fn validate(sim: &Sim) -> Result<(), String> {
    for (p, &n) in sim.lattice.uses.iter().enumerate() {
        if n > 0 && sim.faction(p as u8) != Faction::Lattice {
            return Err(format!(
                "player {p} is not Lattice, but has used it {n} times"
            ));
        }
    }
    Ok(())
}

/// Phase 2, after the engineers and before targets, plans and routes, so
/// that orders given here are routed in the same tick.
pub(crate) fn unit_logic(_sim: &mut Sim) {}

/// Phase 6, after the queued events and before references to dead units
/// are dropped: the place to add or remove units and structures. Returns
/// whether it removed any.
pub(crate) fn resolve(_sim: &mut Sim) -> bool {
    false
}

/// Phase 7: changes each player's income of mass and energy, in units per
/// second, before the income multiplier applies.
pub(crate) fn income(_sim: &Sim, _mass: &mut [f32; MAX_PLAYERS], _energy: &mut [f32; MAX_PLAYERS]) {
}
