//! Brood's unit types: cheap, fast, fragile and many.
//!
//! Nests build the T1 types. The higher ones come only from fusing: each
//! type's [`fuses_into`](UnitType::fuses_into) names the next in its line,
//! and the mass of the result is the sum of what went in, so the stats of
//! each line follow from its T1 unit and the tier table. See
//! `docs/factions.md` for the rules and `docs/units.md` for the numbers.
//!
//! The table follows the ones before it in [`UNIT_TYPES`](super::UNIT_TYPES),
//! so the type at index `k` here has the ID `FIRST + k`.

use super::{
    EXPERIMENTAL_TIER, Flight, Layer, Targets, UnitType, UnitTypeId, Weapon, WeaponKind, unit,
    weapon,
};
use crate::faction::Faction;

/// The ID of the table's first type.
pub(super) const FIRST: u8 = (super::BASTION.len()) as u8;

impl UnitTypeId {
    pub const DRONE: Self = Self(FIRST);
    pub const GNAT: Self = Self(FIRST + 1);
    pub const RAIDER: Self = Self(FIRST + 2);
    pub const SPITTER: Self = Self(FIRST + 3);
    pub const NEEDLER: Self = Self(FIRST + 4);
    pub const WASP: Self = Self(FIRST + 5);
    pub const STINGER: Self = Self(FIRST + 6);
    pub const MAULER: Self = Self(FIRST + 7);
    pub const LOBBER: Self = Self(FIRST + 8);
    pub const THORN: Self = Self(FIRST + 9);
    pub const HORNET: Self = Self(FIRST + 10);
    pub const LOCUST: Self = Self(FIRST + 11);
    pub const RAVAGER: Self = Self(FIRST + 12);
    pub const BOMBARD: Self = Self(FIRST + 13);
    pub const COLOSSUS: Self = Self(FIRST + 14);
}

/// Mass of a T1 land combat unit; every fused land unit's is a multiple.
const T1_LAND: f32 = 30.0;

const RAIDER_GUN: Weapon = Weapon {
    range: 90.0,
    reload: 0.5,
    damage: 4.5,
    speed: 160.0,
    spread: 0.03,
    ..weapon("shard gun", WeaponKind::Direct, Targets::LAND)
};
const SPITTER_MORTAR: Weapon = Weapon {
    range: 320.0,
    min_range: 30.0,
    reload: 3.0,
    damage: 16.2,
    damage_radius: 10.0,
    speed: 60.0,
    spread: 0.03,
    ..weapon("light mortar", WeaponKind::Ballistic, Targets::LAND)
};
const NEEDLE_GUN: Weapon = Weapon {
    range: 200.0,
    reload: 0.4,
    damage: 3.2,
    damage_radius: 4.0,
    speed: 420.0,
    spread: 0.02,
    ..weapon("needle gun", WeaponKind::Direct, Targets::AIR)
};
const WASP_GUN: Weapon = Weapon {
    range: 120.0,
    reload: 0.3,
    damage: 7.0,
    speed: 420.0,
    spread: 0.02,
    ..weapon("air needles", WeaponKind::Direct, Targets::AIR)
};
const STINGER_GUN: Weapon = Weapon {
    range: 90.0,
    reload: 0.5,
    damage: 8.0,
    speed: 200.0,
    spread: 0.03,
    ..weapon("strafing gun", WeaponKind::Direct, Targets::LAND)
};
const MAULER_GUN: Weapon = Weapon {
    range: 110.0,
    reload: 0.5,
    damage: 21.0,
    speed: 160.0,
    spread: 0.02,
    ..weapon("heavy shard gun", WeaponKind::Direct, Targets::LAND)
};
const LOBBER_MORTAR: Weapon = Weapon {
    range: 480.0,
    min_range: 50.0,
    reload: 4.0,
    damage: 96.0,
    damage_radius: 14.0,
    speed: 76.0,
    spread: 0.025,
    ..weapon("mortar", WeaponKind::Ballistic, Targets::LAND)
};
const THORN_GUN: Weapon = Weapon {
    range: 280.0,
    reload: 1.0,
    damage: 39.0,
    damage_radius: 10.0,
    speed: 340.0,
    spread: 0.03,
    ..weapon("thorn burst", WeaponKind::Direct, Targets::AIR)
};
const HORNET_GUN: Weapon = Weapon {
    range: 160.0,
    reload: 0.3,
    damage: 29.0,
    speed: 420.0,
    spread: 0.02,
    ..weapon("heavy air needles", WeaponKind::Direct, Targets::AIR)
};
const LOCUST_GUN: Weapon = Weapon {
    range: 120.0,
    reload: 0.5,
    damage: 31.0,
    speed: 200.0,
    spread: 0.02,
    ..weapon("heavy strafing gun", WeaponKind::Direct, Targets::LAND)
};
const RAVAGER_GUN: Weapon = Weapon {
    range: 150.0,
    reload: 1.0,
    damage: 205.0,
    damage_radius: 3.0,
    speed: 160.0,
    spread: 0.01,
    ..weapon("breaching gun", WeaponKind::Direct, Targets::LAND)
};
const BOMBARD_MORTAR: Weapon = Weapon {
    range: 650.0,
    min_range: 100.0,
    reload: 5.0,
    damage: 410.0,
    damage_radius: 20.0,
    speed: 90.0,
    spread: 0.02,
    ..weapon("heavy mortar", WeaponKind::Ballistic, Targets::LAND)
};
/// The colossus's claws: a heavy blast on whatever comes close. Slow, as
/// the siege walker's shells are, so that much of it is lost on small
/// units.
const COLOSSUS_CLAWS: Weapon = Weapon {
    range: 140.0,
    reload: 2.0,
    damage: 8_600.0,
    damage_radius: 14.0,
    speed: 220.0,
    spread: 0.01,
    ..weapon("claws", WeaponKind::Direct, Targets::LAND)
};
/// Its only answer to aircraft, and to what stays out of the claws' reach.
const COLOSSUS_SPINES: Weapon = Weapon {
    range: 300.0,
    reload: 1.0,
    damage: 1_800.0,
    damage_radius: 8.0,
    speed: 330.0,
    spread: 0.03,
    ..weapon(
        "spine volley",
        WeaponKind::Homing { turn_rate: 3.0 },
        Targets::BOTH,
    )
};

const fn built(name: &'static str, layer: Layer) -> UnitType {
    UnitType {
        faction: Some(Faction::Brood),
        ..unit(name, 1, layer)
    }
}

/// A type that nests cannot build, only fusing. Its build time is that of
/// a unit fused to reach it, for reports.
const fn fused(name: &'static str, tier: u8, layer: Layer) -> UnitType {
    UnitType {
        buildable: false,
        build_time: 5.0,
        faction: Some(Faction::Brood),
        ..unit(name, tier, layer)
    }
}

pub(super) const TYPES: &[UnitType] = &[
    // ---- T1, from nests ----
    // The only engineer: cheap, and builds everything Brood has.
    UnitType {
        radius: 3.0,
        max_speed: 11.0,
        health: 100.0,
        mass: 35.0,
        energy: 280.0,
        build_time: 6.0,
        build_rate: 1.0,
        vision: 160.0,
        ..built("drone", Layer::Land)
    },
    // Unarmed eyes, the only scout.
    UnitType {
        radius: 3.0,
        max_speed: 130.0,
        turn_rate: 3.0,
        flight: Flight::Hover { accel: 45.0 },
        altitude: 80.0,
        clearance: 0,
        health: 40.0,
        mass: 20.0,
        energy: 400.0,
        build_time: 4.0,
        vision: 600.0,
        ..built("gnat", Layer::Air)
    },
    // The line unit: half a light tank, faster, with a shorter reach.
    UnitType {
        radius: 3.0,
        max_speed: 16.0,
        health: 91.0,
        mass: T1_LAND,
        energy: 240.0,
        build_time: 5.0,
        weapons: &[RAIDER_GUN],
        vision: 170.0,
        fuses_into: Some(UnitTypeId::MAULER),
        ..built("raider", Layer::Land)
    },
    // Fires over the crowd in front of it; outranges T1 turrets.
    UnitType {
        radius: 3.0,
        max_speed: 11.0,
        health: 42.0,
        mass: T1_LAND,
        energy: 240.0,
        build_time: 5.0,
        weapons: &[SPITTER_MORTAR],
        vision: 160.0,
        fuses_into: Some(UnitTypeId::LOBBER),
        ..built("spitter", Layer::Land)
    },
    // Anti-air; cannot hit ground units.
    UnitType {
        radius: 3.0,
        max_speed: 14.0,
        health: 72.0,
        mass: T1_LAND,
        energy: 240.0,
        build_time: 5.0,
        weapons: &[NEEDLE_GUN],
        vision: 240.0,
        fuses_into: Some(UnitTypeId::THORN),
        ..built("needler", Layer::Land)
    },
    // Hunts aircraft; hovers, so it can gather to fuse.
    UnitType {
        radius: 4.0,
        max_speed: 110.0,
        turn_rate: 3.5,
        flight: Flight::Hover { accel: 45.0 },
        altitude: 70.0,
        clearance: 0,
        health: 110.0,
        mass: 40.0,
        energy: 600.0,
        build_time: 6.0,
        weapons: &[WASP_GUN],
        vision: 240.0,
        fuses_into: Some(UnitTypeId::HORNET),
        ..built("wasp", Layer::Air)
    },
    // Raids extractors and engineers.
    UnitType {
        radius: 4.0,
        max_speed: 70.0,
        turn_rate: 2.5,
        flight: Flight::Hover { accel: 25.0 },
        altitude: 45.0,
        clearance: 0,
        health: 130.0,
        mass: 50.0,
        energy: 750.0,
        build_time: 7.0,
        weapons: &[STINGER_GUN],
        vision: 220.0,
        fuses_into: Some(UnitTypeId::LOCUST),
        ..built("stinger", Layer::Air)
    },
    // ---- T2, from four T1 ----
    UnitType {
        radius: 5.0,
        max_speed: 13.0,
        health: 520.0,
        mass: 4.0 * T1_LAND,
        energy: 960.0,
        weapons: &[MAULER_GUN],
        vision: 190.0,
        fuses_into: Some(UnitTypeId::RAVAGER),
        ..fused("mauler", 2, Layer::Land)
    },
    UnitType {
        radius: 5.0,
        max_speed: 10.0,
        health: 260.0,
        mass: 4.0 * T1_LAND,
        energy: 960.0,
        weapons: &[LOBBER_MORTAR],
        vision: 180.0,
        fuses_into: Some(UnitTypeId::BOMBARD),
        ..fused("lobber", 2, Layer::Land)
    },
    // The top of the anti-air line.
    UnitType {
        radius: 5.0,
        max_speed: 12.0,
        health: 405.0,
        mass: 4.0 * T1_LAND,
        energy: 960.0,
        weapons: &[THORN_GUN],
        vision: 320.0,
        ..fused("thorn", 2, Layer::Land)
    },
    UnitType {
        radius: 6.0,
        max_speed: 115.0,
        turn_rate: 3.0,
        flight: Flight::Hover { accel: 40.0 },
        altitude: 75.0,
        clearance: 0,
        health: 700.0,
        mass: 160.0,
        energy: 2_400.0,
        weapons: &[HORNET_GUN],
        vision: 280.0,
        ..fused("hornet", 2, Layer::Air)
    },
    UnitType {
        radius: 7.0,
        max_speed: 65.0,
        turn_rate: 2.0,
        flight: Flight::Hover { accel: 20.0 },
        altitude: 50.0,
        clearance: 0,
        health: 900.0,
        mass: 200.0,
        energy: 3_000.0,
        weapons: &[LOCUST_GUN],
        vision: 240.0,
        ..fused("locust", 2, Layer::Air)
    },
    // ---- T3, from four T2 ----
    UnitType {
        radius: 8.0,
        max_speed: 11.0,
        clearance: 2,
        health: 2_990.0,
        mass: 16.0 * T1_LAND,
        energy: 3_840.0,
        weapons: &[RAVAGER_GUN],
        vision: 220.0,
        fuses_into: Some(UnitTypeId::COLOSSUS),
        ..fused("ravager", 3, Layer::Land)
    },
    UnitType {
        radius: 8.0,
        max_speed: 8.0,
        clearance: 2,
        health: 2_080.0,
        mass: 16.0 * T1_LAND,
        energy: 3_840.0,
        weapons: &[BOMBARD_MORTAR],
        vision: 200.0,
        fuses_into: Some(UnitTypeId::COLOSSUS),
        ..fused("bombard", 3, Layer::Land)
    },
    // ---- The experimental, from forty T3 land units ----
    UnitType {
        radius: 18.0,
        max_speed: 6.0,
        clearance: 3,
        health: 220_000.0,
        mass: 640.0 * T1_LAND,
        energy: 153_600.0,
        build_time: 20.0,
        weapons: &[COLOSSUS_CLAWS, COLOSSUS_SPINES],
        vision: 260.0,
        ..fused("colossus", EXPERIMENTAL_TIER, Layer::Land)
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brood::fuse_count;

    fn types() -> impl Iterator<Item = UnitTypeId> {
        (0..TYPES.len() as u8).map(|k| UnitTypeId(FIRST + k))
    }

    #[test]
    fn ids_name_their_types() {
        for (id, name) in [
            (UnitTypeId::DRONE, "drone"),
            (UnitTypeId::RAIDER, "raider"),
            (UnitTypeId::MAULER, "mauler"),
            (UnitTypeId::RAVAGER, "ravager"),
            (UnitTypeId::COLOSSUS, "colossus"),
        ] {
            assert_eq!(id.def().name, name);
        }
        assert!(types().all(|t| t.def().faction == Some(Faction::Brood)));
    }

    /// Nests build T1 and nothing else; every higher type is reached by
    /// fusing the tier below, in the same layer, and weighs what went in.
    #[test]
    fn fusing_reaches_every_higher_type() {
        for t in types() {
            let d = t.def();
            assert_eq!(d.buildable, d.tier == 1, "{}", d.name);
            let from: Vec<_> = types().filter(|f| f.def().fuses_into == Some(t)).collect();
            assert_eq!(from.is_empty(), d.tier == 1, "{}", d.name);
            for f in from {
                let (f, n) = (f.def(), fuse_count(t) as f32);
                assert_eq!((f.tier + 1, f.layer), (d.tier, d.layer), "{}", d.name);
                assert_eq!((f.mass * n, f.energy * n), (d.mass, d.energy), "{}", d.name);
            }
        }
        for t in super::super::BASTION {
            assert_eq!(t.fuses_into, None);
        }
    }

    #[test]
    fn higher_tiers_give_more_combat_value_per_mass() {
        let value = |id: UnitTypeId| id.def().combat_value_per_mass();
        for t in types().filter(|t| t.def().tier == 1) {
            let Some(t2) = t.def().fuses_into else {
                continue;
            };
            let r2 = value(t2) / value(t);
            assert!((1.2..1.4).contains(&r2), "{}: {r2}", t2.def().name);
            if let Some(t3) = t2.def().fuses_into {
                let r3 = value(t3) / value(t);
                assert!((1.6..1.8).contains(&r3), "{}: {r3}", t3.def().name);
            }
        }
        let r = value(UnitTypeId::COLOSSUS) / value(UnitTypeId::RAIDER);
        assert!((1.85..2.15).contains(&r), "colossus: {r}");
    }

    /// Cheaper, faster and weaker one for one than Bastion's units.
    #[test]
    fn units_are_many_and_fragile() {
        let (raider, tank) = (UnitTypeId::RAIDER.def(), UnitTypeId::LIGHT_TANK.def());
        assert!(raider.mass <= 0.5 * tank.mass && raider.health < 0.5 * tank.health);
        assert!(raider.max_speed > 1.3 * tank.max_speed);
        assert!(raider.weapons[0].range < tank.weapons[0].range);
    }
}
