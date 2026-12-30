//! Structure types: a static table, the provisional roster.
//!
//! The values are provisional design values, chosen for matches of about
//! 45 minutes with 8 players on 20 km maps, and to sit beside the unit
//! costs in `unit_types.rs`:
//!
//! - A player starts at 1 mass/s and 20 energy/s. Each base has about 8
//!   deposits, so T1 extractors bring a base to about 17 mass/s in the
//!   first minutes, T2 to about 50 mass/s and T3 to about 150 mass/s.
//! - A factory building units of its own tier drains 6 to 8 mass/s, so a
//!   T1 economy feeds 2 to 3 factories.
//! - Land units cost 8 to 10 energy per mass, aircraft 11 to 20, and
//!   structures about 10 (T1 generators 4, so that a player out of energy
//!   can build its way out), so the energy economy is about ten times the
//!   mass economy in numbers. A generator costs 3.6 to 5 mass per energy/s
//!   of output, so power takes a real share of the mass income and both
//!   resources constrain a player.
//! - Build work is in T1-engineer-seconds: one T1 engineer needs `work`
//!   seconds alone. T2 and T3 engineers work 2.5 and 6 times as fast.
//! - Upgrades (extractors and factories) are done by the structure itself,
//!   in `upgrade_secs` seconds, and cost the next type's `mass` and
//!   `energy`.
//!
//! Structures do not count toward the unit cap. Each player may have up to
//! [`STRUCTURE_CAP`] at once, including those under construction.

mod brood;
mod lattice;

use crate::faction::Faction;
use crate::unit_types::{Layer, Targets, UNIT_TYPES, UnitTypeId, Weapon, WeaponKind, weapon};

/// Most structures one player may have at once.
pub const STRUCTURE_CAP: usize = 1_000;

/// Largest side of a typed structure, in navigation cells.
pub const MAX_TYPED_CELLS: u32 = 6;

/// What a structure does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StructureKind {
    /// A debug obstacle of any size: indestructible, never targeted, and
    /// transparent to shots. Placed only by debug commands.
    Block,
    MassExtractor,
    EnergyGenerator,
    MassStorage,
    EnergyStorage,
    LandFactory,
    AirFactory,
    /// Brood's factory, for land and air units.
    Nest,
    /// A defensive turret, with weapons.
    Turret,
    /// Radar: shows enemies as blips over a wide area, at an energy
    /// upkeep.
    Radar,
    /// Projects a bubble shield that absorbs enemy shots, at an energy
    /// upkeep.
    Shield,
    /// Long-range artillery: a gun that reaches across much of the map.
    Artillery,
    /// The site of a tier 4 unit. Engineers build it as they build any
    /// structure, but when it is complete the unit stands in its place:
    /// see [`StructureType::assembles`].
    Assembly,
    /// A Lattice rail hub: units board and leave trains here.
    RailHub,
    /// A Lattice rail junction: one step of a rail network.
    RailJunction,
}

impl StructureKind {
    pub fn is_factory(self) -> bool {
        matches!(self, Self::LandFactory | Self::AirFactory | Self::Nest)
    }

    /// Whether a factory builds units of a layer.
    pub fn makes(self, layer: Layer) -> bool {
        self == Self::Nest || self.builds() == Some(layer)
    }

    /// The layer of units a factory builds, if it is only one.
    pub fn builds(self) -> Option<Layer> {
        match self {
            Self::LandFactory => Some(Layer::Land),
            Self::AirFactory => Some(Layer::Air),
            _ => None,
        }
    }
}

/// A shield generator's bubble, or a unit's personal shield: see
/// [`UnitType::shield`](crate::UnitType::shield). What follows is the
/// generator's.
///
/// The bubble is a sphere round the centre of the footprint, at ground
/// height. While up, it absorbs every enemy shot that meets its surface
/// from outside, losing that shot's damage from its pool. At zero it
/// drops, and comes back after `recharge_secs` with `restore` of its pool.
/// It regenerates `regen` per second while up. It needs its owner's
/// upkeep paid: when the owner's upkeep goes unpaid, the bubble drops, and
/// it recharges only once the upkeep is paid again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShieldStats {
    pub radius: f32,
    pub health: f32,
    /// Health regained per second while up.
    pub regen: f32,
    /// Seconds a dropped shield stays down.
    pub recharge_secs: f32,
    /// Fraction of `health` a shield comes back with.
    pub restore: f32,
}

impl ShieldStats {
    /// The recharge delay in whole ticks, at least one.
    pub fn recharge_ticks(&self) -> u16 {
        ((self.recharge_secs * crate::sim::TICK_RATE_HZ as f32 + 0.5) as u16).max(1)
    }
}

/// Stats shared by every structure of one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructureType {
    pub name: &'static str,
    pub kind: StructureKind,
    /// Tech tier, 1 to 3. An engineer builds types up to its own tier.
    pub tier: u8,
    /// Side of the square footprint, in navigation cells (10 m).
    pub cells: u32,
    /// Height of the structure's box above the ground, in metres. Shots
    /// hit the box.
    pub height: f32,
    pub health: f32,
    /// Mass and energy cost: of building it, or for a type reached by
    /// upgrade, of the upgrade.
    pub mass: f32,
    pub energy: f32,
    /// Build work in T1-engineer-seconds. Zero for types reached only by
    /// upgrade.
    pub work: f32,
    /// For a type reached by upgrade: seconds the upgrade takes.
    pub upgrade_secs: f32,
    /// The type this one upgrades into, if any.
    pub upgrade_to: Option<StructureTypeId>,
    /// Whether engineers can build it.
    pub buildable: bool,
    /// Output while complete and not upgrading, per second.
    pub mass_income: f32,
    pub energy_income: f32,
    /// Storage added to the owner's caps while complete.
    pub mass_storage: f32,
    pub energy_storage: f32,
    pub weapons: &'static [Weapon],
    /// Radius in which the structure gives its owner vision, in metres.
    /// Sites under construction see too.
    pub vision: f32,
    /// Radius of radar while complete and powered, in metres.
    pub radar: f32,
    /// Energy per second the structure draws while complete. Without it,
    /// the owner's radar goes dark and shields drop.
    pub energy_upkeep: f32,
    /// The bubble of a shield generator.
    pub shield: Option<ShieldStats>,
    /// The faction that may build it, or none if every faction shares
    /// it.
    pub faction: Option<Faction>,
    /// For an [`Assembly`](StructureKind::Assembly) site, the unit that
    /// replaces it once complete. If the owner is at the unit cap, the
    /// finished site stands until there is room.
    pub assembles: Option<UnitTypeId>,
}

impl StructureType {
    /// Whether weapons may aim at it and shots hit it.
    pub fn targetable(&self) -> bool {
        self.kind != StructureKind::Block
    }

    /// Height of a turret's guns above the ground.
    pub fn gun_height(&self) -> f32 {
        0.75 * self.height
    }

    /// Side of the footprint in metres.
    pub fn size_m(&self) -> f32 {
        self.cells as f32 * crate::nav::CELL_M
    }
}

/// An index into [`STRUCTURE_TYPES`]. Commands may carry any value; one
/// that names no type is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StructureTypeId(pub u8);

impl StructureTypeId {
    pub const BLOCK: Self = Self(0);
    pub const MASS_EXTRACTOR_T1: Self = Self(1);
    pub const MASS_EXTRACTOR_T2: Self = Self(2);
    pub const MASS_EXTRACTOR_T3: Self = Self(3);
    pub const ENERGY_GENERATOR_T1: Self = Self(4);
    pub const ENERGY_GENERATOR_T2: Self = Self(5);
    pub const ENERGY_GENERATOR_T3: Self = Self(6);
    pub const MASS_STORAGE: Self = Self(7);
    pub const ENERGY_STORAGE: Self = Self(8);
    pub const LAND_FACTORY_T1: Self = Self(9);
    pub const LAND_FACTORY_T2: Self = Self(10);
    pub const LAND_FACTORY_T3: Self = Self(11);
    pub const AIR_FACTORY_T1: Self = Self(12);
    pub const AIR_FACTORY_T2: Self = Self(13);
    pub const AIR_FACTORY_T3: Self = Self(14);
    pub const POINT_DEFENCE_T1: Self = Self(15);
    pub const POINT_DEFENCE_T2: Self = Self(16);
    pub const ANTI_AIR_T1: Self = Self(17);
    pub const ANTI_AIR_T2: Self = Self(18);
    pub const RADAR_T1: Self = Self(19);
    pub const RADAR_T2: Self = Self(20);
    pub const RADAR_T3: Self = Self(21);
    pub const SHIELD_GENERATOR: Self = Self(22);
    pub const ARTILLERY_T3: Self = Self(23);
    pub const SIEGE_WALKER_SITE: Self = Self(24);

    /// The type's stats, or `None` if the ID names no type.
    pub fn get(self) -> Option<&'static StructureType> {
        STRUCTURE_TYPES.get(usize::from(self.0))
    }

    /// The type's stats.
    ///
    /// # Panics
    ///
    /// If the ID names no type. Stored structures always have a valid
    /// type.
    pub fn def(self) -> &'static StructureType {
        &STRUCTURE_TYPES[usize::from(self.0)]
    }

    /// The type this one was upgraded from, if any.
    pub fn upgrade_from(self) -> Option<Self> {
        (0..STRUCTURE_TYPES.len() as u8)
            .map(Self)
            .find(|t| t.def().upgrade_to == Some(self))
    }

    /// Mass spent on a complete structure of this type: its own cost plus
    /// the costs of the types it was upgraded from.
    pub fn total_mass(self) -> f32 {
        let mut m = self.def().mass;
        let mut t = self;
        while let Some(f) = t.upgrade_from() {
            m += f.def().mass;
            t = f;
        }
        m
    }

    /// The engineer-buildable types, in menu order.
    pub fn buildable() -> impl Iterator<Item = Self> {
        (0..STRUCTURE_TYPES.len() as u8)
            .map(Self)
            .filter(|t| t.def().buildable)
    }
}

// Turret weapons.

/// Point defence T1: far outranges tanks, but not light artillery.
const PD_CANNON: Weapon = Weapon {
    range: 300.0,
    reload: 1.2,
    damage: 45.0,
    speed: 250.0,
    spread: 0.009,
    ..weapon("defence cannon", WeaponKind::Direct, Targets::LAND)
};
/// Point defence T2: outranges every tank and the assault walker, with a
/// small blast, but not artillery, the sniper or the siege walker.
const PD_HEAVY_CANNON: Weapon = Weapon {
    range: 380.0,
    reload: 2.0,
    damage: 200.0,
    damage_radius: 3.0,
    speed: 280.0,
    spread: 0.006,
    ..weapon("heavy defence cannon", WeaponKind::Direct, Targets::LAND)
};
/// Anti-air T1: a fast autocannon with a proximity fuse.
const AA_TURRET_GUN: Weapon = Weapon {
    range: 260.0,
    reload: 0.5,
    damage: 20.0,
    damage_radius: 4.0,
    speed: 480.0,
    spread: 0.02,
    ..weapon("AA turret cannon", WeaponKind::Direct, Targets::AIR)
};
/// Anti-air T2: long-range homing missiles.
const SAM_TURRET: Weapon = Weapon {
    range: 450.0,
    reload: 1.5,
    damage: 160.0,
    speed: 320.0,
    spread: 0.02,
    ..weapon(
        "SAM battery",
        WeaponKind::Homing { turn_rate: 3.0 },
        Targets::AIR,
    )
};

/// Long-range artillery: a slow, inaccurate shell that reaches across a
/// 20 km map from behind the lines. It fires at 45 degrees, so shells
/// drop onto their targets from a quarter of the distance up, and at
/// 12 km the spread scatters them about 70 m to either side. It picks
/// structures before units.
const LONG_RANGE_GUN: Weapon = Weapon {
    range: 12_000.0,
    min_range: 800.0,
    reload: 15.0,
    damage: 4_000.0,
    damage_radius: 30.0,
    speed: 360.0,
    spread: 0.004,
    elevation: std::f32::consts::FRAC_PI_4,
    structures_first: true,
    ..weapon("long-range gun", WeaponKind::Ballistic, Targets::LAND)
};

/// The shield generator's bubble: about two strategic-bomber bombs, or
/// three long-range shells, take it down.
const T3_SHIELD: ShieldStats = ShieldStats {
    radius: 200.0,
    health: 12_000.0,
    regen: 60.0,
    recharge_secs: 20.0,
    restore: 0.5,
};

const fn structure(name: &'static str, kind: StructureKind, tier: u8) -> StructureType {
    StructureType {
        name,
        kind,
        tier,
        cells: 2,
        height: 8.0,
        health: 1_000.0,
        mass: 100.0,
        energy: 500.0,
        work: 10.0,
        upgrade_secs: 0.0,
        upgrade_to: None,
        buildable: true,
        mass_income: 0.0,
        energy_income: 0.0,
        mass_storage: 0.0,
        energy_storage: 0.0,
        weapons: &[],
        vision: 120.0,
        radar: 0.0,
        energy_upkeep: 0.0,
        shield: None,
        faction: Some(Faction::Bastion),
        assembles: None,
    }
}

/// The site of a tier 4 unit of type `id`, for the entry of the same
/// name. It costs what the unit does, a T3 engineer builds it, and its
/// footprint is wide enough that the unit fits on its middle cell however
/// close the structures round it stand.
const fn assembly(id: UnitTypeId, name: &'static str) -> StructureType {
    let u = &UNIT_TYPES[id.0 as usize];
    StructureType {
        cells: 2 * u.clearance as u32 - 1,
        height: u.radius,
        health: 20_000.0,
        mass: u.mass,
        energy: u.energy,
        work: u.build_time * T3_BUILD_RATE,
        vision: 200.0,
        assembles: Some(id),
        faction: u.faction,
        ..structure(name, StructureKind::Assembly, 3)
    }
}

/// A T3 engineer's build rate, in T1-engineer units.
const T3_BUILD_RATE: f32 = UNIT_TYPES[UnitTypeId::ENGINEER_T3.0 as usize].build_rate;

/// Bastion's table, after the debug block, which belongs to nobody.
const BASTION: [StructureType; 25] = [
    // Debug obstacle; any size, from debug commands only.
    StructureType {
        tier: 0,
        cells: 1,
        height: 24.0,
        health: 1.0,
        mass: 0.0,
        energy: 0.0,
        work: 0.0,
        buildable: false,
        vision: 0.0,
        faction: None,
        ..structure("block", StructureKind::Block, 0)
    },
    // ---- Mass extractors: only on deposits, upgraded in place ----
    // The first build on every deposit; pays back in about 25 s.
    StructureType {
        health: 600.0,
        height: 6.0,
        mass: 50.0,
        energy: 500.0,
        work: 10.0,
        mass_income: 2.0,
        upgrade_to: Some(StructureTypeId::MASS_EXTRACTOR_T2),
        vision: 120.0,
        ..structure("T1 mass extractor", StructureKind::MassExtractor, 1)
    },
    // Nearly triples output; the upgrade pays back in about 2.7 minutes.
    StructureType {
        health: 1_500.0,
        height: 8.0,
        mass: 600.0,
        energy: 6_000.0,
        work: 0.0,
        upgrade_secs: 60.0,
        mass_income: 5.7,
        buildable: false,
        upgrade_to: Some(StructureTypeId::MASS_EXTRACTOR_T3),
        vision: 140.0,
        ..structure("T2 mass extractor", StructureKind::MassExtractor, 2)
    },
    // The late-game backbone; the upgrade pays back in about 7 minutes.
    StructureType {
        health: 3_500.0,
        height: 10.0,
        mass: 2_000.0,
        energy: 20_000.0,
        work: 0.0,
        upgrade_secs: 120.0,
        mass_income: 10.8,
        buildable: false,
        vision: 160.0,
        ..structure("T3 mass extractor", StructureKind::MassExtractor, 3)
    },
    // ---- Energy generators: anywhere; each tier is its own structure ----
    // Cheap, small and many: the early energy supply. It costs little
    // energy, so that a player out of energy can build its way out.
    StructureType {
        health: 500.0,
        height: 8.0,
        mass: 75.0,
        energy: 300.0,
        work: 12.0,
        energy_income: 15.0,
        vision: 120.0,
        ..structure("T1 energy generator", StructureKind::EnergyGenerator, 1)
    },
    // About 17% cheaper in mass per energy/s than T1, for mid-game
    // factories.
    StructureType {
        cells: 4,
        health: 2_000.0,
        height: 14.0,
        mass: 500.0,
        energy: 4_000.0,
        work: 60.0,
        energy_income: 120.0,
        vision: 150.0,
        ..structure("T2 energy generator", StructureKind::EnergyGenerator, 2)
    },
    // Feeds T3 factories and upgrades; about 27% cheaper in mass per
    // energy/s than T1, and a prime target for raids.
    StructureType {
        cells: 6,
        health: 5_000.0,
        height: 20.0,
        mass: 2_000.0,
        energy: 16_000.0,
        work: 240.0,
        energy_income: 550.0,
        vision: 180.0,
        ..structure("T3 energy generator", StructureKind::EnergyGenerator, 3)
    },
    // ---- Storage ----
    // Banks mass for upgrades and reclaim, which come in lumps.
    StructureType {
        cells: 3,
        health: 1_000.0,
        mass: 150.0,
        energy: 1_500.0,
        work: 15.0,
        mass_storage: 1_000.0,
        vision: 100.0,
        ..structure("mass storage", StructureKind::MassStorage, 1)
    },
    // Banks energy, so brief stalls do not stop every factory.
    StructureType {
        cells: 3,
        health: 1_000.0,
        mass: 120.0,
        energy: 1_200.0,
        work: 15.0,
        energy_storage: 8_000.0,
        vision: 100.0,
        ..structure("energy storage", StructureKind::EnergyStorage, 1)
    },
    // ---- Land factories: T1 built, T2 and T3 by upgrade ----
    // The first factory; the commander raises it alone in 6 s.
    StructureType {
        cells: 6,
        height: 16.0,
        health: 4_000.0,
        mass: 240.0,
        energy: 2_400.0,
        work: 60.0,
        upgrade_to: Some(StructureTypeId::LAND_FACTORY_T2),
        vision: 200.0,
        ..structure("T1 land factory", StructureKind::LandFactory, 1)
    },
    // Unlocks T2 land units and builds T1 units 1.5 times as fast.
    StructureType {
        cells: 6,
        height: 18.0,
        health: 9_000.0,
        mass: 900.0,
        energy: 9_000.0,
        work: 0.0,
        upgrade_secs: 90.0,
        buildable: false,
        upgrade_to: Some(StructureTypeId::LAND_FACTORY_T3),
        vision: 200.0,
        ..structure("T2 land factory", StructureKind::LandFactory, 2)
    },
    // Unlocks T3 land units.
    StructureType {
        cells: 6,
        height: 20.0,
        health: 20_000.0,
        mass: 2_600.0,
        energy: 26_000.0,
        work: 0.0,
        upgrade_secs: 180.0,
        buildable: false,
        vision: 200.0,
        ..structure("T3 land factory", StructureKind::LandFactory, 3)
    },
    // ---- Air factories: T1 built, T2 and T3 by upgrade ----
    // Aircraft cost more energy, so the air factory does too.
    StructureType {
        cells: 6,
        height: 12.0,
        health: 3_500.0,
        mass: 260.0,
        energy: 2_600.0,
        work: 60.0,
        upgrade_to: Some(StructureTypeId::AIR_FACTORY_T2),
        vision: 200.0,
        ..structure("T1 air factory", StructureKind::AirFactory, 1)
    },
    // Unlocks gunships and transports.
    StructureType {
        cells: 6,
        height: 14.0,
        health: 8_000.0,
        mass: 1_000.0,
        energy: 10_000.0,
        work: 0.0,
        upgrade_secs: 90.0,
        buildable: false,
        upgrade_to: Some(StructureTypeId::AIR_FACTORY_T3),
        vision: 200.0,
        ..structure("T2 air factory", StructureKind::AirFactory, 2)
    },
    // Unlocks fighters, strategic bombers and heavy gunships.
    StructureType {
        cells: 6,
        height: 16.0,
        health: 18_000.0,
        mass: 2_800.0,
        energy: 28_000.0,
        work: 0.0,
        upgrade_secs: 180.0,
        buildable: false,
        vision: 200.0,
        ..structure("T3 air factory", StructureKind::AirFactory, 3)
    },
    // ---- Defences ----
    // Holds off T1 raids: twice the light tank's range, eight times its
    // health.
    StructureType {
        health: 2_500.0,
        height: 10.0,
        mass: 160.0,
        energy: 1_600.0,
        work: 25.0,
        weapons: &[PD_CANNON],
        vision: 340.0,
        ..structure("T1 point defence", StructureKind::Turret, 1)
    },
    // Holds off T2 armies: over twice the main battle tank's range.
    StructureType {
        cells: 3,
        health: 7_000.0,
        height: 12.0,
        mass: 600.0,
        energy: 6_000.0,
        work: 80.0,
        weapons: &[PD_HEAVY_CANNON],
        vision: 420.0,
        ..structure("T2 point defence", StructureKind::Turret, 2)
    },
    // Cheap base cover against light bombers and gunships.
    StructureType {
        health: 1_500.0,
        height: 10.0,
        mass: 120.0,
        energy: 1_200.0,
        work: 20.0,
        weapons: &[AA_TURRET_GUN],
        vision: 300.0,
        ..structure("T1 anti-air turret", StructureKind::Turret, 1)
    },
    // Long-range missiles against T2 and T3 aircraft.
    StructureType {
        cells: 3,
        health: 4_500.0,
        height: 12.0,
        mass: 450.0,
        energy: 4_500.0,
        work: 60.0,
        weapons: &[SAM_TURRET],
        vision: 480.0,
        ..structure("T2 anti-air turret", StructureKind::Turret, 2)
    },
    // ---- Radar: each tier its own structure, like generators ----
    // Early warning round the base; cheap to run.
    StructureType {
        health: 300.0,
        height: 14.0,
        mass: 60.0,
        energy: 500.0,
        work: 15.0,
        vision: 200.0,
        radar: 1_500.0,
        energy_upkeep: 10.0,
        ..structure("T1 radar", StructureKind::Radar, 1)
    },
    // Covers the approaches, and gives artillery targets past vision.
    StructureType {
        health: 900.0,
        height: 20.0,
        mass: 200.0,
        energy: 2_400.0,
        work: 40.0,
        vision: 250.0,
        radar: 3_000.0,
        energy_upkeep: 50.0,
        ..structure("T2 radar", StructureKind::Radar, 2)
    },
    // Sees much of a 20 km map; its upkeep needs a T3 economy.
    StructureType {
        cells: 3,
        health: 1_800.0,
        height: 28.0,
        mass: 750.0,
        energy: 12_000.0,
        work: 120.0,
        vision: 300.0,
        radar: 6_000.0,
        energy_upkeep: 200.0,
        ..structure("T3 radar", StructureKind::Radar, 3)
    },
    // ---- Strategic weapons ----
    // Covers a cluster of the base, about 80 m across. Costs a T3
    // generator's mass, and a fifth of one's output to run.
    StructureType {
        cells: 3,
        health: 3_000.0,
        height: 14.0,
        mass: 1_800.0,
        energy: 18_000.0,
        work: 300.0,
        vision: 200.0,
        energy_upkeep: 150.0,
        shield: Some(T3_SHIELD),
        ..structure("shield generator", StructureKind::Shield, 3)
    },
    // Shells bases from 12 km. As dear as a T3 factory and two T3
    // generators together; a T3 engineer alone needs 100 s of work.
    StructureType {
        cells: 6,
        health: 8_000.0,
        height: 24.0,
        mass: 6_000.0,
        energy: 60_000.0,
        work: 600.0,
        weapons: &[LONG_RANGE_GUN],
        vision: 300.0,
        ..structure("long-range artillery", StructureKind::Artillery, 3)
    },
    // ---- Sites of tier 4 units ----
    assembly(UnitTypeId::SIEGE_WALKER, "siege walker"),
];

/// Every structure type, by ID: Bastion's table, then Brood's, then Lattice's.
pub const STRUCTURE_TYPES: [StructureType;
    BASTION.len() + brood::TYPES.len() + lattice::TYPES.len()] = {
    let mut all = [BASTION[0]; BASTION.len() + brood::TYPES.len() + lattice::TYPES.len()];
    let tables: [&[StructureType]; 3] = [&BASTION, brood::TYPES, lattice::TYPES];
    let (mut n, mut t) = (0, 0);
    while t < tables.len() {
        let mut k = 0;
        while k < tables[t].len() {
            all[n] = tables[t][k];
            n += 1;
            k += 1;
        }
        t += 1;
    }
    all
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit_types::{
        EXPERIMENTAL_TIER, GRAVITY, MAX_RANGE, MAX_STRUCTURE_RANGE, MAX_WEAPONS,
    };

    #[test]
    fn table_is_consistent() {
        for (k, t) in STRUCTURE_TYPES.iter().enumerate() {
            let id = StructureTypeId(k as u8);
            assert!(t.cells >= 1 && t.cells <= MAX_TYPED_CELLS, "{}", t.name);
            assert!(t.weapons.len() <= MAX_WEAPONS);
            if t.kind == StructureKind::Block {
                continue;
            }
            assert!((1..=3).contains(&t.tier), "{}", t.name);
            assert!(t.health > 0.0 && t.mass > 0.0 && t.energy > 0.0 && t.height > 0.0);
            // Built types have work; upgrade types an upgrade time.
            match id.upgrade_from() {
                Some(from) => {
                    assert!(!t.buildable && t.work == 0.0 && t.upgrade_secs > 0.0);
                    assert_eq!(from.def().kind, t.kind);
                    assert_eq!(from.def().tier + 1, t.tier);
                    assert_eq!(from.def().cells, t.cells, "upgrades keep the footprint");
                }
                None => assert!(t.buildable && t.work > 0.0, "{}", t.name),
            }
            for w in t.weapons {
                assert!(w.range <= MAX_STRUCTURE_RANGE && w.reload > 0.0 && w.damage > 0.0);
                assert!(w.min_range < w.range);
                assert!(!matches!(w.kind, WeaponKind::Bomb));
                if w.kind == WeaponKind::Ballistic {
                    assert!(w.speed * w.speed / GRAVITY >= w.range, "{}", w.name);
                }
                if t.kind == StructureKind::Turret {
                    assert!(w.range <= MAX_RANGE);
                }
            }
            assert_eq!(
                matches!(t.kind, StructureKind::Turret | StructureKind::Artillery),
                !t.weapons.is_empty()
            );
            assert_eq!(t.kind == StructureKind::Shield, t.shield.is_some());
            assert_eq!(t.kind == StructureKind::Assembly, t.assembles.is_some());
            if let Some(u) = t.assembles.map(UnitTypeId::def) {
                assert_eq!(u.tier, EXPERIMENTAL_TIER);
                assert_eq!(u.layer, Layer::Land, "a site stands on the ground");
                assert_eq!((t.mass, t.energy, t.name), (u.mass, u.energy, u.name));
                // The unit appears on the middle cell, which must have its
                // clearance whatever stands round the site.
                assert!(t.cells % 2 == 1 && t.cells > 2 * (u32::from(u.clearance) - 1));
            }
            if let Some(sh) = t.shield {
                assert!(sh.radius > 0.5 * t.size_m() && sh.health > 0.0 && sh.regen > 0.0);
                assert!((0.0..=1.0).contains(&sh.restore) && sh.recharge_ticks() > 1);
            }
        }
        assert_eq!(StructureTypeId(200).get(), None);
        assert_eq!(
            StructureTypeId::MASS_EXTRACTOR_T3.total_mass(),
            50.0 + 600.0 + 2_000.0
        );
    }

    #[test]
    fn roster_follows_the_design() {
        // The design of Bastion's roster.
        use super::BASTION as STRUCTURE_TYPES;
        let tiers = |kind| {
            let mut v: Vec<u8> = STRUCTURE_TYPES
                .iter()
                .filter(|t| t.kind == kind)
                .map(|t| t.tier)
                .collect();
            v.sort_unstable();
            v
        };
        assert_eq!(tiers(StructureKind::MassExtractor), [1, 2, 3]);
        assert_eq!(tiers(StructureKind::EnergyGenerator), [1, 2, 3]);
        assert_eq!(tiers(StructureKind::LandFactory), [1, 2, 3]);
        assert_eq!(tiers(StructureKind::AirFactory), [1, 2, 3]);
        assert_eq!(tiers(StructureKind::Turret), [1, 1, 2, 2]);
        assert_eq!(tiers(StructureKind::Radar), [1, 2, 3]);
        assert_eq!(tiers(StructureKind::Shield), [3]);
        assert_eq!(tiers(StructureKind::Artillery), [3]);
        // Long-range artillery reaches about 12 km, fires on radar, and
        // costs more than any other lasting structure.
        let lra = StructureTypeId::ARTILLERY_T3.def();
        let gun = &lra.weapons[0];
        assert!(gun.range >= 10_000.0 && gun.fires_on_radar() && gun.damage_radius >= 20.0);
        assert!(
            STRUCTURE_TYPES
                .iter()
                .all(|t| t.mass <= lra.mass || t.kind == StructureKind::Assembly)
        );
        // Radar reaches further, and costs more to run, by tier. Each tier
        // is built, not upgraded.
        let radars = [
            StructureTypeId::RADAR_T1,
            StructureTypeId::RADAR_T2,
            StructureTypeId::RADAR_T3,
        ];
        for w in radars.windows(2) {
            let (a, b) = (w[0].def(), w[1].def());
            assert!(b.radar > a.radar && b.energy_upkeep > a.energy_upkeep);
        }
        for t in &STRUCTURE_TYPES {
            assert_eq!(t.kind == StructureKind::Radar, t.radar > 0.0, "{}", t.name);
            assert_eq!(
                t.radar > 0.0 || t.shield.is_some(),
                t.energy_upkeep > 0.0,
                "{}",
                t.name
            );
            if t.kind == StructureKind::Radar {
                assert!(t.buildable && t.upgrade_to.is_none());
                assert!(t.radar > 4.0 * t.vision);
            }
            // Turrets see past their reach, except for missiles, which
            // also fire on radar.
            for w in t.weapons {
                if !w.fires_on_radar() {
                    assert!(t.vision >= w.range + 20.0, "{}", t.name);
                }
            }
            if t.kind != StructureKind::Block {
                assert!(t.vision > 0.0, "{}", t.name);
            }
        }
        // Generators are separate structures, not upgrades.
        for t in &STRUCTURE_TYPES {
            if t.kind == StructureKind::EnergyGenerator {
                assert!(t.buildable && t.upgrade_to.is_none());
            }
        }
        // Higher-tier extractors and generators give more per mass spent.
        let output = |id: StructureTypeId| id.def().energy_income / id.def().mass;
        assert!(
            output(StructureTypeId::ENERGY_GENERATOR_T2)
                > output(StructureTypeId::ENERGY_GENERATOR_T1)
        );
        assert!(
            output(StructureTypeId::ENERGY_GENERATOR_T3)
                > output(StructureTypeId::ENERGY_GENERATOR_T2)
        );
        // Point defence far outranges tanks, and the units meant to break
        // it outrange it.
        let gun = |id: StructureTypeId| id.def().weapons[0].range;
        let unit = |id: UnitTypeId| id.def().weapons[0].range;
        for (t1, t2) in [
            (
                StructureTypeId::POINT_DEFENCE_T1,
                StructureTypeId::POINT_DEFENCE_T2,
            ),
            (
                StructureTypeId::SPINE_TURRET_T1,
                StructureTypeId::SPINE_TURRET_T2,
            ),
            (
                StructureTypeId::LATTICE_POINT_DEFENCE_T1,
                StructureTypeId::LATTICE_POINT_DEFENCE_T2,
            ),
        ] {
            assert!(gun(t1) > 1.5 * unit(UnitTypeId::LIGHT_TANK));
            assert!(gun(t2) > 1.3 * unit(UnitTypeId::ASSAULT_WALKER));
            assert!(gun(t1) < unit(UnitTypeId::SPITTER));
            for breaker in [
                UnitTypeId::SIEGE_WALKER,
                UnitTypeId::SNIPER,
                UnitTypeId::LIGHT_ARTILLERY,
                UnitTypeId::LATTICE_FIELD_GUN,
                UnitTypeId::LOBBER,
            ] {
                assert!(gun(t2) < unit(breaker));
            }
        }
        // Anti-air turrets cannot hit ground units.
        for id in [StructureTypeId::ANTI_AIR_T1, StructureTypeId::ANTI_AIR_T2] {
            assert!(
                id.def()
                    .weapons
                    .iter()
                    .all(|w| !w.targets.hits(Layer::Land))
            );
        }
    }
}
