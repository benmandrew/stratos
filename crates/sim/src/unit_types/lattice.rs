//! Lattice's unit types: plain, cheap units for long production runs.
//!
//! The table follows the ones before it in [`UNIT_TYPES`](super::UNIT_TYPES),
//! so the type at index `k` here has the ID `FIRST + k`.
//!
//! Each line gives the same combat value per mass as Bastion's of its
//! tier, in smaller and cheaper units: a Lattice force is a few units
//! larger for its mass, each a little weaker. There are no missiles,
//! gunships or transports: rail does the carrying.

use super::{
    EXPERIMENTAL_TIER, Flight, Layer, Targets, UnitType, UnitTypeId, Weapon, WeaponKind,
    unit as base, weapon,
};
use crate::faction::Faction;

/// The ID of the table's first type.
pub(super) const FIRST: u8 = (super::BASTION.len() + super::brood::TYPES.len()) as u8;

#[allow(clippy::identity_op, reason = "so that the list reads as a sequence")]
impl UnitTypeId {
    pub const LATTICE_ENGINEER_T1: Self = Self(FIRST + 0);
    pub const LATTICE_OUTRIDER: Self = Self(FIRST + 1);
    pub const LATTICE_LINE_TANK: Self = Self(FIRST + 2);
    pub const LATTICE_FIELD_GUN: Self = Self(FIRST + 3);
    pub const LATTICE_AA_CARRIER: Self = Self(FIRST + 4);
    pub const LATTICE_SPOTTER: Self = Self(FIRST + 5);
    pub const LATTICE_FIGHTER: Self = Self(FIRST + 6);
    pub const LATTICE_ENGINEER_T2: Self = Self(FIRST + 7);
    pub const LATTICE_MEDIUM_TANK: Self = Self(FIRST + 8);
    pub const LATTICE_LEVEL_BOMBER: Self = Self(FIRST + 9);
    pub const LATTICE_ENGINEER_T3: Self = Self(FIRST + 10);
    pub const LATTICE_HEAVY_TANK: Self = Self(FIRST + 11);
    pub const LATTICE_HEAVY_GUN: Self = Self(FIRST + 12);
    pub const LATTICE_HEAVY_AA_CARRIER: Self = Self(FIRST + 13);
    pub const LATTICE_HEAVY_FIGHTER: Self = Self(FIRST + 14);
    pub const LATTICE_RAILWAY_GUN: Self = Self(FIRST + 15);
}

const LINE_CANNON: Weapon = Weapon {
    range: 130.0,
    reload: 1.0,
    damage: 16.0,
    speed: 120.0,
    spread: 0.02,
    ..weapon("line cannon", WeaponKind::Direct, Targets::LAND)
};
const FIELD_GUN: Weapon = Weapon {
    range: 420.0,
    min_range: 60.0,
    reload: 4.0,
    damage: 60.0,
    damage_radius: 15.0,
    speed: 72.0,
    spread: 0.03,
    ..weapon("field gun", WeaponKind::Ballistic, Targets::LAND)
};
const AA_GUN: Weapon = Weapon {
    range: 210.0,
    reload: 0.5,
    damage: 12.0,
    damage_radius: 4.0,
    speed: 450.0,
    spread: 0.02,
    ..weapon("AA gun", WeaponKind::Direct, Targets::AIR)
};
const FIGHTER_GUNS: Weapon = Weapon {
    range: 140.0,
    reload: 0.5,
    damage: 16.0,
    speed: 450.0,
    spread: 0.02,
    ..weapon("fighter guns", WeaponKind::Direct, Targets::AIR)
};
const MEDIUM_CANNON: Weapon = Weapon {
    range: 165.0,
    reload: 1.5,
    damage: 90.0,
    speed: 150.0,
    spread: 0.015,
    ..weapon("medium cannon", WeaponKind::Direct, Targets::LAND)
};
const STICK_BOMBS: Weapon = Weapon {
    range: 550.0,
    reload: 4.0,
    damage: 400.0,
    damage_radius: 18.0,
    ..weapon("stick of bombs", WeaponKind::Bomb, Targets::LAND)
};
const HEAVY_CANNON: Weapon = Weapon {
    range: 210.0,
    reload: 1.6,
    damage: 300.0,
    damage_radius: 3.0,
    speed: 160.0,
    spread: 0.012,
    ..weapon("breech cannon", WeaponKind::Direct, Targets::LAND)
};
const HEAVY_GUN: Weapon = Weapon {
    range: 950.0,
    min_range: 150.0,
    reload: 8.0,
    damage: 315.0,
    damage_radius: 30.0,
    speed: 102.0,
    spread: 0.02,
    ..weapon("heavy gun", WeaponKind::Ballistic, Targets::LAND)
};
const HEAVY_AA_GUN: Weapon = Weapon {
    range: 400.0,
    reload: 2.0,
    damage: 130.0,
    damage_radius: 8.0,
    speed: 600.0,
    spread: 0.02,
    ..weapon("heavy AA gun", WeaponKind::Direct, Targets::AIR)
};
/// The slug's reach across its line is its `damage_radius`.
const RAIL_CANNON: Weapon = Weapon {
    range: 3_000.0,
    reload: 20.0,
    damage: 60_000.0,
    damage_radius: 12.0,
    ..weapon("rail cannon", WeaponKind::Slug, Targets::LAND)
};
const HEAVY_FIGHTER_GUNS: Weapon = Weapon {
    range: 180.0,
    reload: 0.5,
    damage: 40.0,
    speed: 480.0,
    spread: 0.02,
    ..weapon("heavy fighter guns", WeaponKind::Direct, Targets::AIR)
};

const fn unit(name: &'static str, tier: u8, layer: Layer) -> UnitType {
    UnitType {
        faction: Some(Faction::Lattice),
        ..base(name, tier, layer)
    }
}

pub(super) const TYPES: &[UnitType] = &[
    // Builds and reclaims; unarmed.
    UnitType {
        radius: 4.0,
        max_speed: 9.0,
        health: 140.0,
        mass: 45.0,
        energy: 360.0,
        build_time: 8.0,
        build_rate: 1.0,
        vision: 160.0,
        ..unit("rail engineer", 1, Layer::Land)
    },
    // Unarmed eyes: cheaper than a scout with a gun, and no radar.
    UnitType {
        radius: 3.0,
        max_speed: 17.0,
        health: 60.0,
        mass: 15.0,
        energy: 120.0,
        build_time: 4.0,
        vision: 420.0,
        ..unit("outrider", 1, Layer::Land)
    },
    // The cheap line unit a factory turns out by the hundred.
    UnitType {
        radius: 4.0,
        max_speed: 10.0,
        health: 240.0,
        mass: 48.0,
        energy: 380.0,
        build_time: 8.0,
        weapons: &[LINE_CANNON],
        vision: 175.0,
        ..unit("line tank", 1, Layer::Land)
    },
    // Outranges direct fire; weak up close.
    UnitType {
        radius: 5.0,
        max_speed: 8.0,
        health: 160.0,
        mass: 72.0,
        energy: 580.0,
        build_time: 11.0,
        weapons: &[FIELD_GUN],
        vision: 160.0,
        ..unit("field gun", 1, Layer::Land)
    },
    // Cheap anti-air; cannot hit ground units.
    UnitType {
        radius: 4.0,
        max_speed: 10.0,
        health: 200.0,
        mass: 56.0,
        energy: 450.0,
        build_time: 8.0,
        weapons: &[AA_GUN],
        vision: 250.0,
        ..unit("anti-air carrier", 1, Layer::Land)
    },
    // Fast, unarmed eyes.
    UnitType {
        radius: 4.0,
        max_speed: 140.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 80.0,
        clearance: 0,
        health: 50.0,
        mass: 26.0,
        energy: 520.0,
        build_time: 6.0,
        vision: 650.0,
        ..unit("spotter plane", 1, Layer::Air)
    },
    // Hunts aircraft; cannot hit ground units.
    UnitType {
        radius: 5.0,
        max_speed: 115.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 75.0,
        clearance: 0,
        health: 200.0,
        mass: 64.0,
        energy: 960.0,
        build_time: 10.0,
        weapons: &[FIGHTER_GUNS],
        vision: 280.0,
        ..unit("fighter", 1, Layer::Air)
    },
    UnitType {
        radius: 5.0,
        max_speed: 8.0,
        health: 450.0,
        mass: 135.0,
        energy: 1_200.0,
        build_time: 20.0,
        build_rate: 2.5,
        vision: 180.0,
        ..unit("T2 rail engineer", 2, Layer::Land)
    },
    // The T2 line unit.
    UnitType {
        radius: 5.0,
        max_speed: 9.0,
        health: 1_050.0,
        mass: 150.0,
        energy: 1_300.0,
        build_time: 22.0,
        weapons: &[MEDIUM_CANNON],
        vision: 215.0,
        ..unit("medium tank", 2, Layer::Land)
    },
    // Bombs structures and clumps in passes.
    UnitType {
        radius: 8.0,
        max_speed: 80.0,
        flight: Flight::Wing {
            g: 2.0,
            accel: 9.0,
            roll: 0.8,
        },
        altitude: 70.0,
        clearance: 0,
        health: 900.0,
        mass: 220.0,
        energy: 3_200.0,
        build_time: 30.0,
        weapons: &[STICK_BOMBS],
        vision: 400.0,
        ..unit("level bomber", 2, Layer::Air)
    },
    UnitType {
        radius: 7.0,
        max_speed: 6.0,
        clearance: 2,
        health: 1_300.0,
        mass: 400.0,
        energy: 3_900.0,
        build_time: 45.0,
        build_rate: 6.0,
        vision: 200.0,
        ..unit("T3 rail engineer", 3, Layer::Land)
    },
    // The T3 line unit, small enough to ride.
    UnitType {
        radius: 9.0,
        max_speed: 7.0,
        clearance: 2,
        health: 4_100.0,
        mass: 400.0,
        energy: 3_800.0,
        build_time: 55.0,
        weapons: &[HEAVY_CANNON],
        vision: 250.0,
        ..unit("heavy tank", 3, Layer::Land)
    },
    // Breaks up clumps and lines from long range.
    UnitType {
        radius: 8.0,
        max_speed: 5.0,
        clearance: 2,
        health: 1_100.0,
        mass: 180.0,
        energy: 1_750.0,
        build_time: 45.0,
        weapons: &[HEAVY_GUN],
        vision: 200.0,
        ..unit("heavy field gun", 3, Layer::Land)
    },
    // Long-range anti-air; cannot hit ground units.
    UnitType {
        radius: 7.0,
        max_speed: 7.0,
        clearance: 2,
        health: 2_000.0,
        mass: 165.0,
        energy: 1_600.0,
        build_time: 34.0,
        weapons: &[HEAVY_AA_GUN],
        vision: 420.0,
        ..unit("heavy anti-air carrier", 3, Layer::Land)
    },
    // Air superiority with guns alone; cannot hit ground units.
    UnitType {
        radius: 6.0,
        max_speed: 130.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 85.0,
        clearance: 0,
        health: 1_450.0,
        mass: 160.0,
        energy: 3_200.0,
        build_time: 32.0,
        weapons: &[HEAVY_FIGHTER_GUNS],
        vision: 350.0,
        ..unit("heavy fighter", 3, Layer::Air)
    },
    // ---- Experimental ----
    // Drives, deploys and fires as `lattice/gun.rs` says. Its site must
    // stand by finished track.
    UnitType {
        radius: 16.0,
        max_speed: 15.0,
        clearance: 3,
        health: 60_000.0,
        mass: 20_000.0,
        energy: 200_000.0,
        build_time: 600.0,
        weapons: &[RAIL_CANNON],
        vision: 400.0,
        rail_bound: true,
        ..unit("railway gun", EXPERIMENTAL_TIER, Layer::Land)
    },
];

#[cfg(test)]
mod tests {
    use super::UnitTypeId as U;
    use super::*;
    use crate::unit_types::UNIT_TYPES;

    /// Lattice's lines grow in combat value per mass as Bastion's do, and
    /// each starts level with Bastion's.
    #[test]
    fn tiers_keep_the_efficiency_rule() {
        let value = |id: U| id.def().combat_value_per_mass();
        let lines = [
            (U::LIGHT_TANK, U::LATTICE_LINE_TANK, 1),
            (U::LIGHT_TANK, U::LATTICE_MEDIUM_TANK, 2),
            (U::LIGHT_TANK, U::LATTICE_HEAVY_TANK, 3),
            (U::LIGHT_ARTILLERY, U::LATTICE_FIELD_GUN, 1),
            (U::LIGHT_ARTILLERY, U::LATTICE_HEAVY_GUN, 3),
            (U::MOBILE_AA, U::LATTICE_AA_CARRIER, 1),
            (U::MOBILE_AA, U::LATTICE_HEAVY_AA_CARRIER, 3),
            (U::INTERCEPTOR, U::LATTICE_FIGHTER, 1),
            (U::INTERCEPTOR, U::LATTICE_HEAVY_FIGHTER, 3),
            (U::LIGHT_BOMBER, U::LATTICE_LEVEL_BOMBER, 2),
        ];
        for (base, id, tier) in lines {
            assert_eq!(id.def().tier, tier, "{}", id.def().name);
            let r = value(id) / value(base);
            let want = match tier {
                1 => 0.95..1.05,
                2 => 1.2..1.4,
                _ => 1.6..1.8,
            };
            assert!(want.contains(&r), "{}: {r}", id.def().name);
        }
    }

    /// Lattice's units are cheaper than Bastion's of the same role, and
    /// none carries others: rail does.
    #[test]
    fn units_are_cheap_and_plain() {
        assert_eq!(UNIT_TYPES[usize::from(FIRST)].name, TYPES[0].name);
        assert_eq!(U::LATTICE_HEAVY_FIGHTER.def().name, "heavy fighter");
        for (a, b) in [
            (U::LATTICE_LINE_TANK, U::LIGHT_TANK),
            (U::LATTICE_MEDIUM_TANK, U::MAIN_BATTLE_TANK),
            (U::LATTICE_HEAVY_TANK, U::ASSAULT_WALKER),
        ] {
            assert!(a.def().mass < b.def().mass && a.def().health < b.def().health);
        }
        assert!(TYPES.iter().all(|t| !t.is_transport()));
    }
}
