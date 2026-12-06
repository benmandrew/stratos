//! Unit types: a static table of placeholder stats.
//!
//! Real stats come with combat and the economy. These types only differ in
//! the things movement needs: layer, footprint, speed and turn rate.

/// The movement layer a unit lives in. The layer set stays open so naval,
/// hover and amphibious layers can be added later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// Follows the navigation grid, on the terrain surface.
    Land,
    /// Ignores the navigation grid, at a fixed height above the terrain.
    Air,
}

/// Stats shared by every unit of one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitType {
    pub name: &'static str,
    pub layer: Layer,
    /// Footprint radius, in metres.
    pub radius: f32,
    /// Top speed, in metres per second.
    pub max_speed: f32,
    /// Fastest turn, in radians per second. Land units turn at once, so
    /// this is only used for air units.
    pub turn_rate: f32,
    /// The clearance class of a land unit: it may only stand in navigation
    /// cells whose clearance is at least this. Zero for air units.
    pub clearance: u8,
}

/// An index into [`UNIT_TYPES`]. Commands may carry any value; one that
/// names no type is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitTypeId(pub u8);

impl UnitTypeId {
    pub const SMALL: Self = Self(0);
    pub const MEDIUM: Self = Self(1);
    pub const LARGE: Self = Self(2);
    pub const AIRCRAFT: Self = Self(3);

    /// The type's stats, or `None` if the ID names no type.
    pub fn get(self) -> Option<&'static UnitType> {
        UNIT_TYPES.get(usize::from(self.0))
    }

    /// The type's stats.
    ///
    /// # Panics
    ///
    /// If the ID names no type. Stored units always have a valid type.
    pub fn def(self) -> &'static UnitType {
        &UNIT_TYPES[usize::from(self.0)]
    }
}

/// Placeholder types: three land sizes, one for each clearance class, and
/// one aircraft.
pub const UNIT_TYPES: [UnitType; 4] = [
    UnitType {
        name: "small",
        layer: Layer::Land,
        radius: 4.0,
        max_speed: 12.0,
        turn_rate: 0.0,
        clearance: 1,
    },
    UnitType {
        name: "medium",
        layer: Layer::Land,
        radius: 7.0,
        max_speed: 9.0,
        turn_rate: 0.0,
        clearance: 2,
    },
    UnitType {
        name: "large",
        layer: Layer::Land,
        radius: 12.0,
        max_speed: 6.0,
        turn_rate: 0.0,
        clearance: 3,
    },
    UnitType {
        name: "aircraft",
        layer: Layer::Air,
        radius: 6.0,
        max_speed: 35.0,
        turn_rate: 0.9,
        clearance: 0,
    },
];

/// The largest footprint radius of any type, for spatial queries.
pub const MAX_RADIUS: f32 = 12.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        for t in &UNIT_TYPES {
            assert!(t.radius <= MAX_RADIUS);
            assert!(t.max_speed > 0.0);
            match t.layer {
                Layer::Land => {
                    assert!((1..=crate::nav::MAX_CLEARANCE).contains(&t.clearance));
                }
                Layer::Air => assert!(t.clearance == 0 && t.turn_rate > 0.0),
            }
        }
        assert_eq!(UnitTypeId(200).get(), None);
    }
}
