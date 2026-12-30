//! Brood's structure types: a nest that builds everything, and little
//! else. They grow in place: extractors upgrade from T1 to T3, and
//! generators and spine turrets to T2, so that T1 drones reach all of them.
//!
//! The table follows the ones before it in [`STRUCTURE_TYPES`](super::STRUCTURE_TYPES),
//! so the type at index `k` here has the ID `FIRST + k`.

use super::{StructureKind, StructureType, StructureTypeId, structure};
use crate::faction::Faction;
use crate::unit_types::{Targets, Weapon, WeaponKind, weapon};

/// The ID of the table's first type.
pub(super) const FIRST: u8 = (super::BASTION.len()) as u8;

impl StructureTypeId {
    pub const SIPHON_T1: Self = Self(FIRST);
    pub const SIPHON_T2: Self = Self(FIRST + 1);
    pub const POWER_CELL_T1: Self = Self(FIRST + 2);
    pub const POWER_CELL_T2: Self = Self(FIRST + 3);
    pub const MASS_VAT: Self = Self(FIRST + 4);
    pub const ENERGY_VAT: Self = Self(FIRST + 5);
    pub const NEST: Self = Self(FIRST + 6);
    pub const SPINE_TURRET_T1: Self = Self(FIRST + 7);
    pub const SPINE_TURRET_T2: Self = Self(FIRST + 8);
    pub const NEEDLE_TURRET: Self = Self(FIRST + 9);
    pub const FEELER: Self = Self(FIRST + 10);
    pub const SIPHON_T3: Self = Self(FIRST + 11);
}

const SPINE_GUN: Weapon = Weapon {
    range: 265.0,
    reload: 0.8,
    damage: 26.0,
    speed: 280.0,
    spread: 0.011,
    ..weapon("spine gun", WeaponKind::Direct, Targets::LAND)
};
const HEAVY_SPINE_GUN: Weapon = Weapon {
    range: 350.0,
    reload: 1.5,
    damage: 125.0,
    damage_radius: 3.0,
    speed: 280.0,
    spread: 0.009,
    ..weapon("heavy spine gun", WeaponKind::Direct, Targets::LAND)
};
const NEEDLE_BATTERY: Weapon = Weapon {
    range: 260.0,
    reload: 0.4,
    damage: 15.0,
    damage_radius: 4.0,
    speed: 450.0,
    spread: 0.02,
    ..weapon("needle battery", WeaponKind::Direct, Targets::AIR)
};

const fn brood(name: &'static str, kind: StructureKind, tier: u8) -> StructureType {
    StructureType {
        faction: Some(Faction::Brood),
        ..structure(name, kind, tier)
    }
}

pub(super) const TYPES: &[StructureType] = &[
    // ---- Mass: on deposits; the third tier is at the end of the table ----
    StructureType {
        health: 450.0,
        height: 6.0,
        mass: 45.0,
        energy: 450.0,
        work: 9.0,
        mass_income: 2.01,
        upgrade_to: Some(StructureTypeId::SIPHON_T2),
        ..brood("T1 siphon", StructureKind::MassExtractor, 1)
    },
    StructureType {
        health: 1_200.0,
        height: 8.0,
        mass: 350.0,
        energy: 3_500.0,
        work: 0.0,
        upgrade_secs: 50.0,
        mass_income: 3.81,
        buildable: false,
        upgrade_to: Some(StructureTypeId::SIPHON_T3),
        vision: 140.0,
        ..brood("T2 siphon", StructureKind::MassExtractor, 2)
    },
    // ---- Energy ----
    StructureType {
        health: 350.0,
        height: 8.0,
        mass: 70.0,
        energy: 280.0,
        work: 11.0,
        energy_income: 15.0,
        upgrade_to: Some(StructureTypeId::POWER_CELL_T2),
        ..brood("T1 power cell", StructureKind::EnergyGenerator, 1)
    },
    // Costs 4.2 mass per energy/s it adds, as Bastion's T2 generator.
    StructureType {
        health: 1_500.0,
        height: 14.0,
        mass: 440.0,
        energy: 3_600.0,
        work: 0.0,
        upgrade_secs: 50.0,
        energy_income: 120.0,
        buildable: false,
        vision: 150.0,
        ..brood("T2 power cell", StructureKind::EnergyGenerator, 2)
    },
    // ---- Storage ----
    StructureType {
        cells: 3,
        health: 700.0,
        mass: 150.0,
        energy: 1_500.0,
        work: 15.0,
        mass_storage: 1_000.0,
        vision: 100.0,
        ..brood("mass vat", StructureKind::MassStorage, 1)
    },
    StructureType {
        cells: 3,
        health: 700.0,
        mass: 120.0,
        energy: 1_200.0,
        work: 15.0,
        energy_storage: 8_000.0,
        vision: 100.0,
        ..brood("energy vat", StructureKind::EnergyStorage, 1)
    },
    // The only factory: T1 land and air units. Its income is not in the
    // table, because it depends on the nests around it; see `crate::brood`.
    StructureType {
        cells: 5,
        height: 12.0,
        health: 2_500.0,
        mass: 220.0,
        energy: 2_200.0,
        work: 45.0,
        vision: 200.0,
        ..brood("nest", StructureKind::Nest, 1)
    },
    // ---- Defences ----
    StructureType {
        health: 1_600.0,
        height: 10.0,
        mass: 120.0,
        energy: 1_200.0,
        work: 18.0,
        weapons: &[SPINE_GUN],
        vision: 305.0,
        upgrade_to: Some(StructureTypeId::SPINE_TURRET_T2),
        ..brood("T1 spine turret", StructureKind::Turret, 1)
    },
    StructureType {
        health: 5_000.0,
        height: 12.0,
        mass: 380.0,
        energy: 3_800.0,
        work: 0.0,
        upgrade_secs: 40.0,
        buildable: false,
        weapons: &[HEAVY_SPINE_GUN],
        vision: 390.0,
        ..brood("T2 spine turret", StructureKind::Turret, 2)
    },
    StructureType {
        health: 1_100.0,
        height: 10.0,
        mass: 100.0,
        energy: 1_000.0,
        work: 16.0,
        weapons: &[NEEDLE_BATTERY],
        vision: 300.0,
        ..brood("needle turret", StructureKind::Turret, 1)
    },
    StructureType {
        health: 250.0,
        height: 14.0,
        mass: 60.0,
        energy: 500.0,
        work: 15.0,
        vision: 200.0,
        radar: 1_800.0,
        energy_upkeep: 15.0,
        ..brood("feeler", StructureKind::Radar, 1)
    },
    // The only T3 structure. It earns less than the other factions' T3
    // extractors, and costs less.
    StructureType {
        health: 2_600.0,
        height: 10.0,
        mass: 1_500.0,
        energy: 15_000.0,
        work: 0.0,
        upgrade_secs: 100.0,
        mass_income: 7.4,
        buildable: false,
        vision: 160.0,
        ..brood("T3 siphon", StructureKind::MassExtractor, 3)
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_name_their_types() {
        for (id, name) in [
            (StructureTypeId::SIPHON_T1, "T1 siphon"),
            (StructureTypeId::NEST, "nest"),
            (StructureTypeId::FEELER, "feeler"),
            (StructureTypeId::SIPHON_T3, "T3 siphon"),
        ] {
            assert_eq!(id.def().name, name);
        }
    }

    /// No shields or long-range guns, no T3 but the siphon, and one factory
    /// type.
    #[test]
    fn roster_follows_the_design() {
        assert!(TYPES.iter().all(|t| t.shield.is_none()));
        let third: Vec<_> = TYPES.iter().filter(|t| t.tier > 2).collect();
        assert_eq!(third, [StructureTypeId::SIPHON_T3.def()]);
        assert!(TYPES.iter().all(|t| t.kind != StructureKind::Artillery));
        assert!(TYPES.iter().all(|t| !t.buildable || t.tier == 1));
        let factories: Vec<_> = TYPES.iter().filter(|t| t.kind.is_factory()).collect();
        assert_eq!(factories, [StructureTypeId::NEST.def()]);
        assert_eq!(factories[0].upgrade_to, None);
    }
}
