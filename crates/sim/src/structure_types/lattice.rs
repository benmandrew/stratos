//! Lattice's structure types: its base, and the hubs and junctions of its
//! rail network. Extractors are nodes of the network too; see
//! [`crate::lattice`].
//!
//! The table follows the ones before it in [`STRUCTURE_TYPES`](super::STRUCTURE_TYPES),
//! so the type at index `k` here has the ID `FIRST + k`.
//!
//! Lattice has no shields and no long-range guns. Its factories are a
//! little cheaper than Bastion's, because it wants many of them, and its
//! turrets a little weaker.

use super::{StructureKind, StructureType, StructureTypeId, assembly, structure as base};
use crate::faction::Faction;
use crate::unit_types::{Targets, UnitTypeId, Weapon, WeaponKind, weapon};

/// The ID of the table's first type.
pub(super) const FIRST: u8 = (super::BASTION.len() + super::brood::TYPES.len()) as u8;

#[allow(clippy::identity_op, reason = "so that the list reads as a sequence")]
impl StructureTypeId {
    pub const LATTICE_HUB: Self = Self(FIRST + 0);
    pub const LATTICE_JUNCTION: Self = Self(FIRST + 1);
    pub const LATTICE_MASS_EXTRACTOR_T1: Self = Self(FIRST + 2);
    pub const LATTICE_MASS_EXTRACTOR_T2: Self = Self(FIRST + 3);
    pub const LATTICE_MASS_EXTRACTOR_T3: Self = Self(FIRST + 4);
    pub const LATTICE_ENERGY_GENERATOR_T1: Self = Self(FIRST + 5);
    pub const LATTICE_ENERGY_GENERATOR_T2: Self = Self(FIRST + 6);
    pub const LATTICE_ENERGY_GENERATOR_T3: Self = Self(FIRST + 7);
    pub const LATTICE_MASS_STORAGE: Self = Self(FIRST + 8);
    pub const LATTICE_ENERGY_STORAGE: Self = Self(FIRST + 9);
    pub const LATTICE_LAND_FACTORY_T1: Self = Self(FIRST + 10);
    pub const LATTICE_LAND_FACTORY_T2: Self = Self(FIRST + 11);
    pub const LATTICE_LAND_FACTORY_T3: Self = Self(FIRST + 12);
    pub const LATTICE_AIR_FACTORY_T1: Self = Self(FIRST + 13);
    pub const LATTICE_AIR_FACTORY_T2: Self = Self(FIRST + 14);
    pub const LATTICE_AIR_FACTORY_T3: Self = Self(FIRST + 15);
    pub const LATTICE_POINT_DEFENCE_T1: Self = Self(FIRST + 16);
    pub const LATTICE_POINT_DEFENCE_T2: Self = Self(FIRST + 17);
    pub const LATTICE_ANTI_AIR_T1: Self = Self(FIRST + 18);
    pub const LATTICE_ANTI_AIR_T2: Self = Self(FIRST + 19);
    pub const LATTICE_RADAR_T1: Self = Self(FIRST + 20);
    pub const LATTICE_RADAR_T2: Self = Self(FIRST + 21);
    pub const LATTICE_RADAR_T3: Self = Self(FIRST + 22);
    pub const LATTICE_RAILWAY_GUN_SITE: Self = Self(FIRST + 23);
}

const LINE_TURRET_GUN: Weapon = Weapon {
    range: 220.0,
    reload: 1.0,
    damage: 32.0,
    speed: 190.0,
    spread: 0.011,
    ..weapon("turret cannon", WeaponKind::Direct, Targets::LAND)
};
const HEAVY_TURRET_GUN: Weapon = Weapon {
    range: 300.0,
    reload: 1.6,
    damage: 140.0,
    damage_radius: 3.0,
    speed: 230.0,
    spread: 0.009,
    ..weapon("heavy turret cannon", WeaponKind::Direct, Targets::LAND)
};
const AA_POST_GUN: Weapon = Weapon {
    range: 250.0,
    reload: 0.5,
    damage: 17.0,
    damage_radius: 4.0,
    speed: 480.0,
    spread: 0.02,
    ..weapon("AA post gun", WeaponKind::Direct, Targets::AIR)
};
const HEAVY_AA_POST_GUN: Weapon = Weapon {
    range: 420.0,
    reload: 1.0,
    damage: 85.0,
    damage_radius: 8.0,
    speed: 420.0,
    spread: 0.02,
    ..weapon("heavy AA post gun", WeaponKind::Direct, Targets::AIR)
};

const fn structure(name: &'static str, kind: StructureKind, tier: u8) -> StructureType {
    StructureType {
        faction: Some(Faction::Lattice),
        ..base(name, kind, tier)
    }
}

pub(super) const TYPES: &[StructureType] = &[
    // The heart of a network: units board and leave trains here, and only
    // extractors linked to one pay.
    StructureType {
        cells: 3,
        health: 3_000.0,
        height: 10.0,
        mass: 200.0,
        energy: 2_000.0,
        work: 40.0,
        vision: 180.0,
        ..structure("rail hub", StructureKind::RailHub, 1)
    },
    // A step of the network, quick to build and quick to die.
    StructureType {
        cells: 1,
        health: 400.0,
        height: 4.0,
        mass: 10.0,
        energy: 100.0,
        work: 3.0,
        vision: 60.0,
        ..structure("rail junction", StructureKind::RailJunction, 1)
    },
    StructureType {
        health: 550.0,
        mass: 45.0,
        energy: 450.0,
        work: 9.0,
        mass_income: 2.0,
        upgrade_to: Some(StructureTypeId::LATTICE_MASS_EXTRACTOR_T2),
        ..structure("T1 rail extractor", StructureKind::MassExtractor, 1)
    },
    StructureType {
        health: 1_400.0,
        height: 10.0,
        mass: 560.0,
        energy: 5_600.0,
        work: 0.0,
        upgrade_secs: 60.0,
        mass_income: 6.0,
        buildable: false,
        upgrade_to: Some(StructureTypeId::LATTICE_MASS_EXTRACTOR_T3),
        vision: 140.0,
        ..structure("T2 rail extractor", StructureKind::MassExtractor, 2)
    },
    StructureType {
        health: 3_200.0,
        height: 12.0,
        mass: 1_900.0,
        energy: 19_000.0,
        work: 0.0,
        upgrade_secs: 120.0,
        mass_income: 13.8,
        buildable: false,
        vision: 160.0,
        ..structure("T3 rail extractor", StructureKind::MassExtractor, 3)
    },
    StructureType {
        health: 450.0,
        mass: 70.0,
        energy: 300.0,
        work: 12.0,
        energy_income: 14.0,
        ..structure("T1 boiler", StructureKind::EnergyGenerator, 1)
    },
    StructureType {
        cells: 4,
        health: 1_800.0,
        height: 14.0,
        mass: 460.0,
        energy: 3_700.0,
        work: 55.0,
        energy_income: 110.0,
        vision: 150.0,
        ..structure("T2 boiler", StructureKind::EnergyGenerator, 2)
    },
    StructureType {
        cells: 6,
        health: 4_500.0,
        height: 20.0,
        mass: 1_800.0,
        energy: 14_500.0,
        work: 220.0,
        energy_income: 500.0,
        vision: 180.0,
        ..structure("T3 boiler", StructureKind::EnergyGenerator, 3)
    },
    StructureType {
        cells: 3,
        mass: 150.0,
        energy: 1_500.0,
        work: 15.0,
        mass_storage: 1_000.0,
        vision: 100.0,
        ..structure("mass yard", StructureKind::MassStorage, 1)
    },
    StructureType {
        cells: 3,
        mass: 120.0,
        energy: 1_200.0,
        work: 15.0,
        energy_storage: 8_000.0,
        vision: 100.0,
        ..structure("energy yard", StructureKind::EnergyStorage, 1)
    },
    StructureType {
        cells: 6,
        height: 16.0,
        health: 3_600.0,
        mass: 210.0,
        energy: 2_100.0,
        work: 60.0,
        upgrade_to: Some(StructureTypeId::LATTICE_LAND_FACTORY_T2),
        vision: 200.0,
        ..structure("T1 assembly works", StructureKind::LandFactory, 1)
    },
    StructureType {
        cells: 6,
        height: 18.0,
        health: 8_000.0,
        mass: 800.0,
        energy: 8_000.0,
        work: 0.0,
        upgrade_secs: 80.0,
        buildable: false,
        upgrade_to: Some(StructureTypeId::LATTICE_LAND_FACTORY_T3),
        vision: 200.0,
        ..structure("T2 assembly works", StructureKind::LandFactory, 2)
    },
    StructureType {
        cells: 6,
        height: 20.0,
        health: 18_000.0,
        mass: 2_300.0,
        energy: 23_000.0,
        work: 0.0,
        upgrade_secs: 160.0,
        buildable: false,
        vision: 200.0,
        ..structure("T3 assembly works", StructureKind::LandFactory, 3)
    },
    StructureType {
        cells: 6,
        height: 12.0,
        health: 3_200.0,
        mass: 240.0,
        energy: 2_400.0,
        work: 60.0,
        upgrade_to: Some(StructureTypeId::LATTICE_AIR_FACTORY_T2),
        vision: 200.0,
        ..structure("T1 aircraft works", StructureKind::AirFactory, 1)
    },
    StructureType {
        cells: 6,
        height: 14.0,
        health: 7_000.0,
        mass: 920.0,
        energy: 9_200.0,
        work: 0.0,
        upgrade_secs: 80.0,
        buildable: false,
        upgrade_to: Some(StructureTypeId::LATTICE_AIR_FACTORY_T3),
        vision: 200.0,
        ..structure("T2 aircraft works", StructureKind::AirFactory, 2)
    },
    StructureType {
        cells: 6,
        height: 16.0,
        health: 16_000.0,
        mass: 2_500.0,
        energy: 25_000.0,
        work: 0.0,
        upgrade_secs: 160.0,
        buildable: false,
        vision: 200.0,
        ..structure("T3 aircraft works", StructureKind::AirFactory, 3)
    },
    StructureType {
        health: 2_000.0,
        height: 10.0,
        mass: 130.0,
        energy: 1_300.0,
        work: 20.0,
        weapons: &[LINE_TURRET_GUN],
        vision: 260.0,
        ..structure("T1 gun post", StructureKind::Turret, 1)
    },
    StructureType {
        cells: 3,
        health: 5_600.0,
        height: 12.0,
        mass: 480.0,
        energy: 4_800.0,
        work: 65.0,
        weapons: &[HEAVY_TURRET_GUN],
        vision: 340.0,
        ..structure("T2 gun post", StructureKind::Turret, 2)
    },
    StructureType {
        health: 1_200.0,
        height: 10.0,
        mass: 100.0,
        energy: 1_000.0,
        work: 16.0,
        weapons: &[AA_POST_GUN],
        vision: 290.0,
        ..structure("T1 anti-air post", StructureKind::Turret, 1)
    },
    StructureType {
        cells: 3,
        health: 3_600.0,
        height: 12.0,
        mass: 360.0,
        energy: 3_600.0,
        work: 50.0,
        weapons: &[HEAVY_AA_POST_GUN],
        vision: 450.0,
        ..structure("T2 anti-air post", StructureKind::Turret, 2)
    },
    StructureType {
        health: 280.0,
        height: 14.0,
        mass: 60.0,
        energy: 500.0,
        work: 15.0,
        vision: 200.0,
        radar: 1_400.0,
        energy_upkeep: 10.0,
        ..structure("T1 signal mast", StructureKind::Radar, 1)
    },
    StructureType {
        health: 800.0,
        height: 20.0,
        mass: 190.0,
        energy: 2_300.0,
        work: 40.0,
        vision: 250.0,
        radar: 2_800.0,
        energy_upkeep: 45.0,
        ..structure("T2 signal mast", StructureKind::Radar, 2)
    },
    StructureType {
        cells: 3,
        health: 1_600.0,
        height: 28.0,
        mass: 700.0,
        energy: 11_000.0,
        work: 120.0,
        vision: 300.0,
        radar: 5_600.0,
        energy_upkeep: 180.0,
        ..structure("T3 signal mast", StructureKind::Radar, 3)
    },
    assembly(UnitTypeId::LATTICE_RAILWAY_GUN, "railway gun"),
];
