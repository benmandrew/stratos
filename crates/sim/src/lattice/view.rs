//! What a Lattice player sees of its own rail and assembly lines. Nothing
//! here is ever given for another player.

use super::gun::DEPLOY_TICKS;
use super::{RailView, line};
use crate::math::Vec2;
use crate::structures::StructureHandle;
use crate::transports::Passenger;
use crate::unit_types::UnitTypeId;
use crate::units::UnitHandle;
use crate::view::PlayerView;

/// One of the player's own units on the rails.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiderInfo {
    pub unit: Passenger,
    pub pos: Vec2,
    /// The ends of the link it is on, in the order it passes them.
    pub from: Vec2,
    pub to: Vec2,
    /// Where its order takes it once it is off.
    pub goal: Vec2,
}

/// A factory's run of one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineInfo {
    pub unit_type: UnitTypeId,
    /// Units of the type finished in a row.
    pub built: u32,
    /// What the run multiplies the factory's speed by, for that type.
    pub rate: f32,
}

impl PlayerView<'_> {
    /// The player's own rail network; empty for a player without one.
    pub fn rail(&self) -> RailView {
        self.sim.rail(self.player)
    }

    /// The player's own units on the rails.
    pub fn riders(&self) -> impl Iterator<Item = RiderInfo> + '_ {
        let trips = self.sim.lattice.trips.iter();
        trips.filter(move |t| t.owner == self.player).flat_map(|t| {
            t.riders.iter().map(move |r| RiderInfo {
                unit: r.unit,
                pos: r.pos(),
                from: r.from,
                to: r.to,
                goal: t.goal(),
            })
        })
    }

    /// How far one of the player's own railway guns is deployed, from 0,
    /// packed, to 1, ready to fire; `None` for any other unit.
    pub fn deployed(&self, unit: UnitHandle) -> Option<f32> {
        let i = self.sim.units.dense_index(unit)?;
        let gun = self.sim.gun(i)?;
        (self.sim.units.owner[i] == self.player)
            .then(|| f32::from(gun.deployed) / f32::from(DEPLOY_TICKS))
    }

    /// The run of one type that one of the player's own factories is on.
    pub fn assembly_line(&self, factory: StructureHandle) -> Option<LineInfo> {
        let j = self.sim.structures.dense_index(factory)?;
        if self.sim.structures.owner[j] != self.player {
            return None;
        }
        line::of(self.sim, j).map(|l| LineInfo {
            unit_type: l.unit_type,
            built: l.built,
            rate: l.rate(),
        })
    }
}
