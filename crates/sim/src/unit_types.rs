//! Unit types and their weapons: a static table, the provisional roster.
//!
//! The values are provisional design values, chosen to fit the principles
//! in `docs/game-design.md`:
//!
//! - Matches of about 45 minutes: T1 units take seconds to build, T3 units
//!   more than a minute.
//! - Combat value per mass grows by tier: about 1.3× at T2 and 1.7× at T3,
//!   relative to T1, and 2× at tier 4. Combat value is `sqrt(health ×
//!   damage per second)`, a personal shield counting as health; the test
//!   at the bottom checks the ratios along the main lines.
//! - T1 keeps late roles: scouts, raiders, cheap anti-air and engineers.
//! - Mobile anti-air cannot hit ground units.
//! - Artillery and missiles outrange direct fire; the sniper has long
//!   range and slow, heavy shots.
//! - Every type sees a little beyond its direct-fire range. Artillery and
//!   missiles see less than they reach, so they rely on others' vision or
//!   radar. Scouts and air scouts see furthest, and the land scout
//!   carries a small radar.
//!
//! Tier 4 units, the experimentals, are built by T3 engineers from a site
//! in the open, not by factories: see `StructureKind::Assembly`.
//!
//! The commander is outside the roster: one per player, placed at the
//! match start and never built. It builds T1 structures fast, fights well
//! and gives its owner the base income and storage, so losing it loses
//! the match and the income with it.

mod brood;
mod lattice;

use crate::faction::Faction;
use crate::sim::TICK_RATE_HZ;
use crate::structure_types::{ShieldStats, StructureTypeId};

/// The movement layer a unit lives in. The layer set stays open so naval,
/// hover and amphibious layers can be added later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// Follows the navigation grid, on the terrain surface.
    Land,
    /// Ignores the navigation grid, at a fixed height above the terrain.
    Air,
}

/// The layers a weapon can hit, as a bit set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets(u8);

impl Targets {
    pub const LAND: Self = Self(1);
    pub const AIR: Self = Self(2);
    pub const BOTH: Self = Self(3);

    pub const fn hits(self, layer: Layer) -> bool {
        let bit = match layer {
            Layer::Land => 1,
            Layer::Air => 2,
        };
        self.0 & bit != 0
    }
}

/// How a weapon delivers its damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WeaponKind {
    /// A straight, fast projectile with no drop. Leads a moving target
    /// linearly, and an aircraft along its turn.
    Direct,
    /// A shell on an analytic gravity arc, leading a moving target
    /// linearly: the low solution at `speed`, or at a fixed
    /// [`Weapon::elevation`]. Usually with area damage.
    Ballistic,
    /// A missile that steers towards its target at up to `turn_rate`
    /// radians per second, and flies straight on if the target dies.
    Homing { turn_rate: f32 },
    /// Dropped from an aircraft with the aircraft's velocity, then falls.
    /// `range` is how far the bomber looks for targets; it releases when
    /// the predicted impact lies within half the damage radius of the
    /// target.
    Bomb,
    /// A ray resolved in the tick it fires, through units and terrain. A
    /// beam of more than one tick repeats the ray every tick, re-aimed,
    /// for `beam_ticks` ticks; `damage` applies on each.
    Instant { beam_ticks: u16 },
    /// A solid shot that flies its whole range in the tick it is fired,
    /// in a straight line through its target, and damages every enemy
    /// within `damage_radius` of the line. Only terrain and enemy shields
    /// stop it.
    Slug,
}

/// One weapon of a unit type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weapon {
    pub name: &'static str,
    pub kind: WeaponKind,
    /// Furthest reach, in metres, between the centres of shooter and
    /// target.
    pub range: f32,
    /// Targets nearer than this are ignored, in metres.
    pub min_range: f32,
    /// Seconds between shots, or between the starts of a beam.
    pub reload: f32,
    /// Damage per hit, or per tick of a beam.
    pub damage: f32,
    /// Radius of area damage around the impact, in metres; zero for a
    /// single target.
    pub damage_radius: f32,
    /// Projectile speed, in metres per second. Unused by instant weapons.
    pub speed: f32,
    /// Largest angular error of a shot, in radians.
    pub spread: f32,
    /// Launch angle of a ballistic shell above the horizontal, in
    /// radians. Zero takes the low arc at `speed`. Otherwise every shell
    /// leaves at this angle, with the speed that lands it on the target,
    /// and falls back to the low arc at `speed` when the target stands
    /// too high for the angle.
    pub elevation: f32,
    /// Whether the weapon picks the nearest enemy structure, armed or
    /// not, before any unit: long-range artillery, whose scatter wastes
    /// its shells on single units.
    pub structures_first: bool,
    pub targets: Targets,
}

impl Weapon {
    /// Whether the weapon may fire at a target its owner sees only on
    /// radar: artillery and missiles. Direct fire, instant hits and bombs
    /// need vision.
    pub fn fires_on_radar(&self) -> bool {
        matches!(self.kind, WeaponKind::Ballistic | WeaponKind::Homing { .. })
    }

    /// Whether the weapon needs a line of fire clear of terrain to take or
    /// fire at a target: direct fire and instant hits, which fly straight.
    /// Shells arc, missiles climb and bombs fall, so they do not.
    pub fn needs_line_of_fire(&self) -> bool {
        matches!(
            self.kind,
            WeaponKind::Direct | WeaponKind::Instant { .. } | WeaponKind::Slug
        )
    }

    /// Ticks between searches for a new target. A search costs about the
    /// square of the range, so weapons past [`LONG_RANGE_M`] search once a
    /// second instead of twice: the long-range artillery's search covers a
    /// 12 km circle, 36,000 grid cells, and it reloads in 15 s anyway.
    pub fn scan_period(&self) -> u64 {
        if self.range > LONG_RANGE_M {
            crate::combat::LONG_SCAN_PERIOD
        } else {
            crate::combat::SCAN_PERIOD
        }
    }

    /// The reload time in whole ticks, at least one.
    pub fn reload_ticks(&self) -> u16 {
        ((self.reload * TICK_RATE_HZ as f32 + 0.5) as u16).max(1)
    }

    /// Mean damage per second against a single target.
    pub fn dps(&self) -> f32 {
        let per_shot = match self.kind {
            WeaponKind::Instant { beam_ticks } => self.damage * f32::from(beam_ticks),
            _ => self.damage,
        };
        per_shot / self.reload
    }
}

/// Stats shared by every unit of one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitType {
    pub name: &'static str,
    /// Tech tier: 1 to 3 from factories or by fusing, or
    /// [`EXPERIMENTAL_TIER`] from a site or by fusing.
    pub tier: u8,
    pub layer: Layer,
    /// Footprint radius, in metres. Also the radius of the bounding sphere
    /// that projectiles hit.
    pub radius: f32,
    /// Top speed, in metres per second.
    pub max_speed: f32,
    /// Fastest yaw, in radians per second, of a hovering aircraft. Land
    /// units turn at once, and fixed-wing aircraft turn as their
    /// sideways force allows, so neither uses it.
    pub turn_rate: f32,
    /// How the unit flies: [`Flight::Ground`] for land units.
    pub flight: Flight,
    /// Height an aircraft cruises at above the terrain, in metres; zero
    /// for land units.
    pub altitude: f32,
    /// The clearance class of a land unit: it may only stand in navigation
    /// cells whose clearance is at least this. Zero for air units.
    pub clearance: u8,
    pub health: f32,
    /// Mass cost.
    pub mass: f32,
    /// Energy cost.
    pub energy: f32,
    /// Seconds to build at a factory of its tier, or for a tier 4 unit by
    /// one T3 engineer.
    pub build_time: f32,
    pub weapons: &'static [Weapon],
    /// Build rate of an engineer, in T1-engineer units: the T1 engineer
    /// has 1. Zero for every other type.
    pub build_rate: f32,
    /// Radius in which the unit gives its owner vision, in metres.
    pub vision: f32,
    /// Radius in which the unit gives its owner radar, in metres; zero for
    /// most types.
    pub radar: f32,
    /// Whether it can be built: every type but the commander and those
    /// reached only by fusing. Factories build those below tier 4; see
    /// [`UnitType::factory_built`].
    pub buildable: bool,
    /// Whether the unit moves only on its owner's track: see `lattice`.
    pub rail_bound: bool,
    /// Income the unit gives its owner while alive, per second.
    pub mass_income: f32,
    pub energy_income: f32,
    /// Storage the unit adds to its owner's caps while alive.
    pub mass_storage: f32,
    pub energy_storage: f32,
    /// Transport slots: how much land cargo the unit carries. Zero for
    /// every type but the transport. See [`UnitType::cargo_slots`].
    pub capacity: u8,
    /// The faction that may build it, or none if every faction shares it.
    pub faction: Option<Faction>,
    /// A personal shield, which covers the unit's own bounding sphere. While
    /// it is up it takes the damage of every hit in place of the unit, and
    /// a shot it stops has no blast. It needs no energy.
    pub shield: Option<ShieldStats>,
    /// The next type in the unit's line, which several of them fuse into;
    /// see [`crate::brood`].
    pub fuses_into: Option<UnitTypeId>,
}

/// Standard gravity, in metres per second squared, for sideways forces
/// given in g.
pub const G: f32 = 9.81;

/// A fixed-wing aircraft never flies slower than this share of its top
/// speed.
pub const STALL_SHARE: f32 = 0.5;

/// How an aircraft flies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flight {
    /// A land unit.
    Ground,
    /// A fixed-wing aircraft: always on the move, at least
    /// [`STALL_SHARE`] of its top speed, along its heading. It turns as
    /// fast as a sideways force of `g` allows, so its turn radius grows
    /// with the square of its speed, and it takes `roll` seconds to roll
    /// into its tightest turn. Its speed changes by `accel` m/s².
    Wing { g: f32, accel: f32, roll: f32 },
    /// A hovering aircraft: it accelerates and brakes at `accel` m/s² in
    /// any direction, can stop, and turns to face apart from its course
    /// at the type's `turn_rate`.
    Hover { accel: f32 },
}

/// Land units with a footprint radius up to this, in metres, take one
/// transport slot; up to [`MEDIUM_CARGO_M`], two; up to
/// [`LARGE_CARGO_M`], four. Larger ones do not fit.
pub const SMALL_CARGO_M: f32 = 5.0;
pub const MEDIUM_CARGO_M: f32 = 8.0;
pub const LARGE_CARGO_M: f32 = 10.0;

impl UnitType {
    /// Whether factories build it: every buildable type below tier 4.
    pub fn factory_built(&self) -> bool {
        self.buildable && self.tier < EXPERIMENTAL_TIER
    }

    /// Transport slots the unit takes, by footprint radius: 1, 2 or 4.
    /// Zero for units that cannot board: aircraft, the commander, which
    /// no faction owns, and land units too large for a transport, such as
    /// the assault walker and every tier 4 unit.
    pub fn cargo_slots(&self) -> u8 {
        if self.layer != Layer::Land || self.faction.is_none() {
            0
        } else if self.radius <= SMALL_CARGO_M {
            1
        } else if self.radius <= MEDIUM_CARGO_M {
            2
        } else if self.radius <= LARGE_CARGO_M {
            4
        } else {
            0
        }
    }

    /// A fixed-wing aircraft's sideways acceleration limit and speed
    /// change, in m/s², and its roll time in seconds.
    pub fn wing(&self) -> Option<(f32, f32, f32)> {
        match self.flight {
            Flight::Wing { g, accel, roll } => Some((g * G, accel, roll)),
            _ => None,
        }
    }

    pub fn hovers(&self) -> bool {
        matches!(self.flight, Flight::Hover { .. })
    }

    /// The fastest turn at `speed`, in radians per second: what the
    /// sideways force allows for a fixed-wing aircraft, the type's yaw
    /// rate for others.
    pub fn turn_rate_at(&self, speed: f32) -> f32 {
        match self.flight {
            Flight::Wing { g, .. } => g * G / speed.max(1.0),
            _ => self.turn_rate,
        }
    }

    /// The tightest turn radius at `speed`, in metres, of a fixed-wing
    /// aircraft; zero for others.
    pub fn turn_radius_at(&self, speed: f32) -> f32 {
        match self.flight {
            Flight::Wing { g, .. } => speed * speed / (g * G),
            _ => 0.0,
        }
    }

    /// Whether the type carries land units.
    pub fn is_transport(&self) -> bool {
        self.capacity > 0
    }

    /// Whether the type builds, repairs and reclaims.
    pub fn is_engineer(&self) -> bool {
        self.build_rate > 0.0
    }

    /// Height of the unit's centre above its position: half the radius for
    /// land units, whose position is on the ground; zero for aircraft.
    pub fn centre_height(&self) -> f32 {
        match self.layer {
            Layer::Land => 0.5 * self.radius,
            Layer::Air => 0.0,
        }
    }

    /// Damage per second of all weapons together.
    pub fn dps(&self) -> f32 {
        self.weapons.iter().map(Weapon::dps).sum()
    }

    /// `sqrt(health × damage per second)` per unit of mass. A personal
    /// shield counts as health.
    pub fn combat_value_per_mass(&self) -> f32 {
        let shield = self.shield.map_or(0.0, |s| s.health);
        ((self.health + shield) * self.dps()).sqrt() / self.mass
    }
}

/// An index into [`UNIT_TYPES`]. Commands may carry any value; one that
/// names no type is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitTypeId(pub u8);

impl UnitTypeId {
    pub const ENGINEER_T1: Self = Self(0);
    pub const SCOUT: Self = Self(1);
    pub const LIGHT_TANK: Self = Self(2);
    pub const LIGHT_ARTILLERY: Self = Self(3);
    pub const MOBILE_AA: Self = Self(4);
    pub const AIR_SCOUT: Self = Self(5);
    pub const INTERCEPTOR: Self = Self(6);
    pub const LIGHT_BOMBER: Self = Self(7);
    pub const ENGINEER_T2: Self = Self(8);
    pub const MAIN_BATTLE_TANK: Self = Self(9);
    pub const MISSILE_LAUNCHER: Self = Self(10);
    pub const MOBILE_FLAK: Self = Self(11);
    pub const GUNSHIP: Self = Self(12);
    pub const TRANSPORT: Self = Self(13);
    pub const ENGINEER_T3: Self = Self(14);
    pub const ASSAULT_WALKER: Self = Self(15);
    pub const HEAVY_ARTILLERY: Self = Self(16);
    pub const HEAVY_AA: Self = Self(17);
    pub const SNIPER: Self = Self(18);
    pub const AIR_SUPERIORITY: Self = Self(19);
    pub const STRATEGIC_BOMBER: Self = Self(20);
    pub const HEAVY_GUNSHIP: Self = Self(21);
    /// One per player, outside the roster.
    pub const COMMANDER: Self = Self(22);
    /// Tier 4: built from a site by T3 engineers.
    pub const SIEGE_WALKER: Self = Self(23);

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

    pub fn is_commander(self) -> bool {
        self == Self::COMMANDER
    }

    /// The types factories can build, in table order.
    pub fn roster() -> impl Iterator<Item = Self> {
        (0..UNIT_TYPES.len() as u8)
            .map(Self)
            .filter(|t| t.def().factory_built())
    }

    /// The structure type whose finished site becomes this unit, for a
    /// tier 4 type.
    pub fn assembly_site(self) -> Option<StructureTypeId> {
        StructureTypeId::buildable().find(|s| s.def().assembles == Some(self))
    }
}

/// The most weapons any type carries.
pub const MAX_WEAPONS: usize = 2;

/// The tier of units built from a site in the open instead of in a
/// factory: the experimentals.
pub const EXPERIMENTAL_TIER: u8 = 4;

/// The largest footprint radius of any type. Spatial queries reach only as
/// far as the largest unit on the map needs; see
/// [`LayerGrid::max_radius`](crate::spatial::LayerGrid::max_radius).
pub const MAX_RADIUS: f32 = 18.0;

/// The longest weapon range of any unit type, in metres.
pub const MAX_RANGE: f32 = 1_000.0;

/// Weapons that reach further than this, in metres, look for new targets
/// less often: see [`Weapon::scan_period`].
pub const LONG_RANGE_M: f32 = 2_000.0;

/// The longest weapon range of anything, structures included, in metres.
pub const MAX_STRUCTURE_RANGE: f32 = 12_000.0;

/// Gravity for shells and bombs, in metres per second squared.
pub const GRAVITY: f32 = 9.81;

// Weapons. Ranges in metres, reload in seconds, speed in metres per
// second, spread in radians.

pub(crate) const fn weapon(name: &'static str, kind: WeaponKind, targets: Targets) -> Weapon {
    Weapon {
        name,
        kind,
        range: 0.0,
        min_range: 0.0,
        reload: 1.0,
        damage: 0.0,
        damage_radius: 0.0,
        speed: 0.0,
        spread: 0.0,
        elevation: 0.0,
        structures_first: false,
        targets,
    }
}

/// Scout: a light machine gun, enough to pick off engineers and scouts.
const SCOUT_GUN: Weapon = Weapon {
    range: 80.0,
    reload: 0.5,
    damage: 5.0,
    speed: 200.0,
    spread: 0.04,
    ..weapon("machine gun", WeaponKind::Direct, Targets::LAND)
};
const LIGHT_CANNON: Weapon = Weapon {
    range: 140.0,
    reload: 1.0,
    damage: 20.0,
    speed: 120.0,
    spread: 0.02,
    ..weapon("light cannon", WeaponKind::Direct, Targets::LAND)
};
const LIGHT_HOWITZER: Weapon = Weapon {
    range: 450.0,
    min_range: 60.0,
    reload: 4.0,
    damage: 75.0,
    damage_radius: 16.0,
    speed: 75.0,
    spread: 0.03,
    ..weapon("light howitzer", WeaponKind::Ballistic, Targets::LAND)
};
const AA_AUTOCANNON: Weapon = Weapon {
    range: 220.0,
    reload: 0.5,
    damage: 15.0,
    damage_radius: 4.0,
    speed: 450.0,
    spread: 0.02,
    ..weapon("AA autocannon", WeaponKind::Direct, Targets::AIR)
};
const INTERCEPTOR_GUNS: Weapon = Weapon {
    range: 140.0,
    reload: 0.5,
    damage: 20.0,
    speed: 450.0,
    spread: 0.02,
    ..weapon("air cannons", WeaponKind::Direct, Targets::AIR)
};
const LIGHT_BOMB: Weapon = Weapon {
    range: 500.0,
    reload: 4.0,
    damage: 250.0,
    damage_radius: 15.0,
    ..weapon("light bomb", WeaponKind::Bomb, Targets::LAND)
};
const MBT_CANNON: Weapon = Weapon {
    range: 170.0,
    reload: 1.5,
    damage: 120.0,
    speed: 150.0,
    spread: 0.015,
    ..weapon("heavy cannon", WeaponKind::Direct, Targets::LAND)
};
const TACTICAL_MISSILE: Weapon = Weapon {
    range: 650.0,
    min_range: 80.0,
    reload: 6.0,
    damage: 150.0,
    damage_radius: 4.0,
    speed: 60.0,
    spread: 0.05,
    ..weapon(
        "tactical missile",
        WeaponKind::Homing { turn_rate: 1.5 },
        Targets::LAND,
    )
};
const FLAK: Weapon = Weapon {
    range: 280.0,
    reload: 1.0,
    damage: 45.0,
    damage_radius: 10.0,
    speed: 330.0,
    spread: 0.03,
    ..weapon("flak", WeaponKind::Direct, Targets::AIR)
};
const PULSE_LASER: Weapon = Weapon {
    range: 120.0,
    reload: 0.5,
    damage: 30.0,
    spread: 0.01,
    ..weapon(
        "pulse laser",
        WeaponKind::Instant { beam_ticks: 1 },
        Targets::LAND,
    )
};
const WALKER_CANNON: Weapon = Weapon {
    range: 220.0,
    reload: 2.0,
    damage: 300.0,
    damage_radius: 3.0,
    speed: 160.0,
    spread: 0.01,
    ..weapon("siege cannon", WeaponKind::Direct, Targets::LAND)
};
const WALKER_BEAM: Weapon = Weapon {
    range: 160.0,
    reload: 1.0,
    damage: 14.0,
    spread: 0.005,
    ..weapon(
        "heavy beam",
        WeaponKind::Instant { beam_ticks: 10 },
        Targets::LAND,
    )
};
const HEAVY_HOWITZER: Weapon = Weapon {
    range: 1_000.0,
    min_range: 150.0,
    reload: 8.0,
    damage: 420.0,
    damage_radius: 32.0,
    speed: 105.0,
    spread: 0.02,
    ..weapon("heavy howitzer", WeaponKind::Ballistic, Targets::LAND)
};
const AA_MISSILE: Weapon = Weapon {
    range: 400.0,
    reload: 2.0,
    damage: 160.0,
    speed: 300.0,
    spread: 0.05,
    ..weapon("SAM", WeaponKind::Homing { turn_rate: 3.0 }, Targets::AIR)
};
const SNIPER_RIFLE: Weapon = Weapon {
    range: 450.0,
    reload: 20.0,
    damage: 600.0,
    speed: 400.0,
    spread: 0.002,
    ..weapon("rail rifle", WeaponKind::Direct, Targets::LAND)
};
const ASF_MISSILE: Weapon = Weapon {
    range: 300.0,
    reload: 2.0,
    damage: 200.0,
    speed: 330.0,
    spread: 0.03,
    ..weapon(
        "air-to-air missile",
        WeaponKind::Homing { turn_rate: 4.0 },
        Targets::AIR,
    )
};
const HEAVY_BOMB: Weapon = Weapon {
    range: 700.0,
    reload: 6.0,
    damage: 2_500.0,
    damage_radius: 30.0,
    ..weapon("heavy bomb", WeaponKind::Bomb, Targets::LAND)
};
const GUNSHIP_BEAM: Weapon = Weapon {
    range: 150.0,
    reload: 1.5,
    damage: 24.0,
    spread: 0.005,
    ..weapon(
        "gunship beam",
        WeaponKind::Instant { beam_ticks: 10 },
        Targets::LAND,
    )
};

const fn unit(name: &'static str, tier: u8, layer: Layer) -> UnitType {
    UnitType {
        name,
        tier,
        layer,
        radius: 4.0,
        max_speed: 10.0,
        turn_rate: 0.0,
        flight: Flight::Ground,
        altitude: 0.0,
        clearance: 1,
        health: 100.0,
        mass: 50.0,
        energy: 250.0,
        build_time: 10.0,
        weapons: &[],
        build_rate: 0.0,
        vision: 150.0,
        radar: 0.0,
        buildable: true,
        rail_bound: false,
        mass_income: 0.0,
        energy_income: 0.0,
        mass_storage: 0.0,
        energy_storage: 0.0,
        capacity: 0,
        faction: Some(Faction::Bastion),
        shield: None,
        fuses_into: None,
    }
}

/// The siege walker's twin guns, fired together. They outrange every
/// turret and destroy most of what they hit, but slowly: a crowd of small
/// units, or an equal mass that closes in, takes most of their shots on
/// one unit each.
const TWIN_SIEGE_CANNONS: Weapon = Weapon {
    range: 400.0,
    reload: 4.0,
    damage: 36_000.0,
    damage_radius: 10.0,
    speed: 220.0,
    spread: 0.01,
    ..weapon("twin siege cannons", WeaponKind::Direct, Targets::LAND)
};
/// The siege walker's own cover against aircraft.
const SIEGE_FLAK: Weapon = Weapon {
    range: 250.0,
    reload: 0.5,
    damage: 60.0,
    damage_radius: 12.0,
    speed: 330.0,
    spread: 0.03,
    ..weapon("siege flak", WeaponKind::Direct, Targets::AIR)
};
const SIEGE_WALKER_SHIELD: ShieldStats = ShieldStats {
    radius: 18.0,
    health: 20_000.0,
    regen: 100.0,
    recharge_secs: 20.0,
    restore: 0.5,
};

/// The commander's gun: outranges the main battle tank, and hits like
/// one and a half.
const COMMANDER_CANNON: Weapon = Weapon {
    range: 200.0,
    reload: 1.2,
    damage: 150.0,
    damage_radius: 2.0,
    speed: 160.0,
    spread: 0.01,
    ..weapon("commander cannon", WeaponKind::Direct, Targets::LAND)
};

/// Bastion's table: its roster, then the commander, which every faction
/// shares, then its tier 4 types.
const BASTION: [UnitType; 24] = [
    // ---- T1 land ----
    // Builds and reclaims; unarmed.
    UnitType {
        radius: 4.0,
        max_speed: 9.0,
        health: 150.0,
        mass: 50.0,
        energy: 400.0,
        build_time: 8.0,
        build_rate: 1.0,
        vision: 160.0,
        ..unit("T1 engineer", 1, Layer::Land)
    },
    // Fast and fragile: finds the enemy, picks off engineers.
    UnitType {
        radius: 3.0,
        max_speed: 18.0,
        health: 80.0,
        mass: 20.0,
        energy: 160.0,
        build_time: 4.0,
        weapons: &[SCOUT_GUN],
        vision: 450.0,
        radar: 700.0,
        ..unit("scout", 1, Layer::Land)
    },
    // The cheap direct-fire line unit, and later a raider.
    UnitType {
        radius: 4.0,
        max_speed: 11.0,
        health: 300.0,
        mass: 60.0,
        energy: 480.0,
        build_time: 10.0,
        weapons: &[LIGHT_CANNON],
        vision: 180.0,
        ..unit("light tank", 1, Layer::Land)
    },
    // Outranges direct fire; weak up close, with a minimum range.
    UnitType {
        radius: 5.0,
        max_speed: 8.0,
        health: 200.0,
        mass: 90.0,
        energy: 720.0,
        build_time: 14.0,
        weapons: &[LIGHT_HOWITZER],
        vision: 160.0,
        ..unit("light artillery", 1, Layer::Land)
    },
    // Cheap anti-air, useful all game; cannot hit ground units.
    UnitType {
        radius: 4.0,
        max_speed: 10.0,
        health: 250.0,
        mass: 70.0,
        energy: 560.0,
        build_time: 10.0,
        weapons: &[AA_AUTOCANNON],
        vision: 260.0,
        ..unit("mobile anti-air", 1, Layer::Land)
    },
    // ---- T1 air ----
    // Fast, unarmed eyes.
    UnitType {
        radius: 4.0,
        max_speed: 150.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 80.0,
        clearance: 0,
        health: 60.0,
        mass: 30.0,
        energy: 600.0,
        build_time: 6.0,
        vision: 700.0,
        ..unit("air scout", 1, Layer::Air)
    },
    // Hunts aircraft; cannot hit ground units.
    UnitType {
        radius: 5.0,
        max_speed: 120.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 75.0,
        clearance: 0,
        health: 250.0,
        mass: 80.0,
        energy: 1_200.0,
        build_time: 12.0,
        weapons: &[INTERCEPTOR_GUNS],
        vision: 300.0,
        ..unit("interceptor", 1, Layer::Air)
    },
    // Raids clumps and engineers in passes.
    UnitType {
        radius: 7.0,
        max_speed: 80.0,
        flight: Flight::Wing {
            g: 2.0,
            accel: 10.0,
            roll: 0.7,
        },
        altitude: 65.0,
        clearance: 0,
        health: 350.0,
        mass: 140.0,
        energy: 2_000.0,
        build_time: 18.0,
        weapons: &[LIGHT_BOMB],
        vision: 400.0,
        ..unit("light bomber", 1, Layer::Air)
    },
    // ---- T2 land ----
    UnitType {
        radius: 5.0,
        max_speed: 8.0,
        health: 500.0,
        mass: 150.0,
        energy: 1_350.0,
        build_time: 20.0,
        build_rate: 2.5,
        vision: 180.0,
        ..unit("T2 engineer", 2, Layer::Land)
    },
    // The T2 line unit.
    UnitType {
        radius: 6.0,
        max_speed: 9.0,
        clearance: 2,
        health: 1_400.0,
        mass: 200.0,
        energy: 1_800.0,
        build_time: 30.0,
        weapons: &[MBT_CANNON],
        vision: 220.0,
        ..unit("main battle tank", 2, Layer::Land)
    },
    // Slow homing missiles from beyond direct-fire range.
    UnitType {
        radius: 6.0,
        max_speed: 8.0,
        clearance: 2,
        health: 600.0,
        mass: 130.0,
        energy: 1_200.0,
        build_time: 25.0,
        weapons: &[TACTICAL_MISSILE],
        vision: 200.0,
        ..unit("mobile missile launcher", 2, Layer::Land)
    },
    // Area anti-air; cannot hit ground units.
    UnitType {
        radius: 6.0,
        max_speed: 9.0,
        clearance: 2,
        health: 900.0,
        mass: 125.0,
        energy: 1_100.0,
        build_time: 22.0,
        weapons: &[FLAK],
        vision: 320.0,
        ..unit("mobile flak", 2, Layer::Land)
    },
    // ---- T2 air ----
    // Hovers over ground targets with a pulse laser.
    UnitType {
        radius: 7.0,
        max_speed: 50.0,
        turn_rate: 1.6,
        flight: Flight::Hover { accel: 8.0 },
        altitude: 35.0,
        clearance: 0,
        health: 900.0,
        mass: 300.0,
        energy: 3_500.0,
        build_time: 35.0,
        weapons: &[PULSE_LASER],
        vision: 240.0,
        ..unit("gunship", 2, Layer::Air)
    },
    // Carries land units; unarmed. Eight slots: eight T1 units, four
    // medium units or two heavy artillery.
    UnitType {
        capacity: 8,
        radius: 10.0,
        max_speed: 60.0,
        turn_rate: 0.8,
        flight: Flight::Hover { accel: 5.0 },
        altitude: 45.0,
        clearance: 0,
        health: 1_200.0,
        mass: 180.0,
        energy: 2_500.0,
        build_time: 30.0,
        vision: 240.0,
        ..unit("transport", 2, Layer::Air)
    },
    // ---- T3 land ----
    UnitType {
        radius: 7.0,
        max_speed: 6.0,
        clearance: 2,
        health: 1_500.0,
        mass: 450.0,
        energy: 4_500.0,
        build_time: 45.0,
        build_rate: 6.0,
        vision: 200.0,
        ..unit("T3 engineer", 3, Layer::Land)
    },
    // The T3 line unit: a siege cannon and a sustained beam.
    UnitType {
        radius: 11.0,
        max_speed: 6.0,
        clearance: 3,
        health: 6_000.0,
        mass: 600.0,
        energy: 6_000.0,
        build_time: 80.0,
        weapons: &[WALKER_CANNON, WALKER_BEAM],
        vision: 260.0,
        ..unit("assault walker", 3, Layer::Land)
    },
    // Breaks up clumps and lines from very long range.
    UnitType {
        radius: 9.0,
        max_speed: 5.0,
        clearance: 2,
        health: 1_500.0,
        mass: 240.0,
        energy: 2_400.0,
        build_time: 60.0,
        weapons: &[HEAVY_HOWITZER],
        vision: 200.0,
        ..unit("mobile heavy artillery", 3, Layer::Land)
    },
    // Long-range homing anti-air; cannot hit ground units.
    UnitType {
        radius: 8.0,
        max_speed: 7.0,
        clearance: 2,
        health: 2_600.0,
        mass: 220.0,
        energy: 2_200.0,
        build_time: 45.0,
        weapons: &[AA_MISSILE],
        vision: 420.0,
        ..unit("heavy anti-air", 3, Layer::Land)
    },
    // Long range, slow heavy shots; fragile up close. Its combat value is
    // under its tier's, since range lets it fire long before it is hit.
    UnitType {
        radius: 6.0,
        max_speed: 8.0,
        clearance: 2,
        health: 1_000.0,
        mass: 220.0,
        energy: 2_200.0,
        build_time: 50.0,
        weapons: &[SNIPER_RIFLE],
        vision: 490.0,
        ..unit("sniper", 3, Layer::Land)
    },
    // ---- T3 air ----
    // Air superiority with homing missiles; cannot hit ground units.
    UnitType {
        radius: 6.0,
        max_speed: 140.0,
        flight: Flight::Wing {
            g: 4.0,
            accel: 25.0,
            roll: 0.4,
        },
        altitude: 85.0,
        clearance: 0,
        health: 1_800.0,
        mass: 200.0,
        energy: 4_000.0,
        build_time: 40.0,
        weapons: &[ASF_MISSILE],
        vision: 400.0,
        ..unit("air-superiority fighter", 3, Layer::Air)
    },
    // Heavy area bombs in slow passes.
    UnitType {
        radius: 12.0,
        max_speed: 90.0,
        flight: Flight::Wing {
            g: 1.5,
            accel: 8.0,
            roll: 0.9,
        },
        altitude: 90.0,
        clearance: 0,
        health: 4_000.0,
        mass: 720.0,
        energy: 12_000.0,
        build_time: 90.0,
        weapons: &[HEAVY_BOMB],
        vision: 450.0,
        ..unit("strategic bomber", 3, Layer::Air)
    },
    // A flying fortress with a sustained beam.
    UnitType {
        radius: 11.0,
        max_speed: 40.0,
        turn_rate: 1.2,
        flight: Flight::Hover { accel: 5.0 },
        altitude: 40.0,
        clearance: 0,
        health: 5_000.0,
        mass: 880.0,
        energy: 10_000.0,
        build_time: 90.0,
        weapons: &[GUNSHIP_BEAM],
        vision: 280.0,
        ..unit("heavy gunship", 3, Layer::Air)
    },
    // ---- Outside the roster ----
    // The commander: builds T1 structures ten times as fast as a T1
    // engineer, so it raises the first factory alone in 6 s and the
    // opening extractors in a second each, which keeps an opening of one
    // unit as quick as the old three engineers; later it is a T1 builder
    // worth almost two T3 engineers. Eight times a walker's health per
    // mass, but slow: a little slower than an engineer, as in Supreme
    // Commander, so it can hold its base, not raid. It carries the base
    // income and storage.
    UnitType {
        radius: 10.0,
        max_speed: 8.0,
        clearance: 3,
        health: 12_000.0,
        mass: 2_000.0,
        energy: 20_000.0,
        build_time: 300.0,
        weapons: &[COMMANDER_CANNON],
        build_rate: 10.0,
        vision: 400.0,
        buildable: false,
        mass_income: 1.0,
        energy_income: 20.0,
        mass_storage: 500.0,
        energy_storage: 5_000.0,
        faction: None,
        ..unit("commander", 1, Layer::Land)
    },
    // ---- Tier 4: built from a site ----
    // The siege walker: breaks a fortified line that an equal mass of
    // assault walkers cannot, by outranging its turrets and soaking its
    // fire. Slow, and one unit, so it can be gone round. Its cost is its
    // site's: see `StructureTypeId::SIEGE_WALKER_SITE`.
    UnitType {
        radius: 18.0,
        max_speed: 4.0,
        clearance: 3,
        health: 260_000.0,
        mass: 20_000.0,
        energy: 200_000.0,
        build_time: 500.0,
        weapons: &[TWIN_SIEGE_CANNONS, SIEGE_FLAK],
        vision: 420.0,
        shield: Some(SIEGE_WALKER_SHIELD),
        ..unit("siege walker", EXPERIMENTAL_TIER, Layer::Land)
    },
];

/// Every unit type, by ID: Bastion's table, then Brood's, then Lattice's.
pub const UNIT_TYPES: [UnitType; BASTION.len() + brood::TYPES.len() + lattice::TYPES.len()] = {
    let mut all = [BASTION[0]; BASTION.len() + brood::TYPES.len() + lattice::TYPES.len()];
    let tables: [&[UnitType]; 3] = [&BASTION, brood::TYPES, lattice::TYPES];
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
    use crate::sim::TICK_SECONDS;

    #[test]
    fn table_is_consistent() {
        for t in &UNIT_TYPES {
            assert!(t.radius <= MAX_RADIUS, "{}", t.name);
            assert!(t.max_speed > 0.0);
            assert!(t.max_speed * TICK_SECONDS <= crate::spatial::max_step(t.layer));
            assert!((1..=EXPERIMENTAL_TIER).contains(&t.tier));
            if let Some(sh) = t.shield {
                // The shield is the unit's own bounding sphere. A carried
                // unit keeps no shield state, so none may board.
                assert_eq!(sh.radius, t.radius, "{}", t.name);
                assert!(sh.health > 0.0 && sh.regen > 0.0 && sh.recharge_ticks() > 1);
                assert!((0.0..=1.0).contains(&sh.restore));
                assert_eq!(t.cargo_slots(), 0, "{}", t.name);
            }
            assert!(t.health > 0.0 && t.mass > 0.0 && t.energy > 0.0 && t.build_time > 0.0);
            assert!(t.weapons.len() <= MAX_WEAPONS);
            match t.layer {
                Layer::Land => {
                    assert!((1..=crate::nav::MAX_CLEARANCE).contains(&t.clearance));
                    assert_eq!(t.flight, Flight::Ground);
                    assert_eq!(t.altitude, 0.0);
                }
                Layer::Air => {
                    assert_eq!(t.clearance, 0);
                    assert!(t.altitude >= 30.0, "{}", t.name);
                    match t.flight {
                        Flight::Ground => panic!("{} cannot fly", t.name),
                        Flight::Wing { g, accel, roll } => {
                            assert!(g > 0.0 && accel > 0.0 && roll > 0.0, "{}", t.name);
                        }
                        Flight::Hover { accel } => {
                            assert!(accel > 0.0 && t.turn_rate > 0.0, "{}", t.name);
                        }
                    }
                }
            }
            for w in t.weapons {
                let reach = match w.kind {
                    WeaponKind::Slug => 3.0 * MAX_RANGE,
                    _ => MAX_RANGE,
                };
                assert!(w.range <= reach && w.min_range < w.range, "{}", w.name);
                assert!(w.reload > 0.0 && w.damage > 0.0 && w.spread >= 0.0);
                match w.kind {
                    WeaponKind::Bomb => assert_eq!(t.layer, Layer::Air),
                    WeaponKind::Instant { beam_ticks } => {
                        assert!(beam_ticks >= 1 && beam_ticks <= w.reload_ticks());
                    }
                    WeaponKind::Ballistic => {
                        // The arc reaches full range at 45 degrees.
                        assert!(w.speed * w.speed / GRAVITY >= w.range, "{}", w.name);
                    }
                    WeaponKind::Slug => assert!(w.damage_radius > 0.0),
                    _ => assert!(w.speed > 0.0),
                }
            }
        }
        assert_eq!(UnitTypeId(200).get(), None);
    }

    /// Every anti-air shot flies at least twice as fast as the fastest
    /// aircraft, so that it can catch one flying away.
    #[test]
    fn anti_air_outpaces_aircraft() {
        let fastest = UNIT_TYPES
            .iter()
            .filter(|t| t.layer == Layer::Air)
            .map(|t| t.max_speed)
            .fold(0.0f32, f32::max);
        let structures = crate::structure_types::STRUCTURE_TYPES
            .iter()
            .flat_map(|s| s.weapons);
        let weapons = UNIT_TYPES.iter().flat_map(|t| t.weapons).chain(structures);
        let mut seen = 0;
        for w in weapons.filter(|w| w.targets.hits(Layer::Air)) {
            if !matches!(w.kind, WeaponKind::Instant { .. }) {
                assert!(w.speed >= 2.0 * fastest, "{} at {} m/s", w.name, w.speed);
                seen += 1;
            }
        }
        assert!(seen >= 7, "{seen} anti-air weapons");
    }

    /// A fixed-wing aircraft's turn rate and radius follow from its
    /// sideways force; a hovering one turns at its own rate.
    #[test]
    fn turns_follow_the_flight_model() {
        let fighter = UnitTypeId::INTERCEPTOR.def();
        let (lateral, _, _) = fighter.wing().unwrap();
        assert_eq!(lateral, 4.0 * G);
        let v = fighter.max_speed;
        assert_eq!(fighter.turn_rate_at(v), lateral / v);
        assert_eq!(fighter.turn_radius_at(v), v * v / lateral);
        // Half the speed, a quarter of the radius.
        let ratio = fighter.turn_radius_at(v) / fighter.turn_radius_at(0.5 * v);
        assert!((ratio - 4.0).abs() < 1e-4);
        let gunship = UnitTypeId::GUNSHIP.def();
        assert!(gunship.hovers() && gunship.wing().is_none());
        assert_eq!(gunship.turn_rate_at(v), gunship.turn_rate);
        assert_eq!(gunship.turn_radius_at(v), 0.0);
    }

    #[test]
    fn roster_follows_the_design() {
        // The design of Bastion's roster.
        use super::BASTION as UNIT_TYPES;
        let count = |tier, layer| {
            UNIT_TYPES
                .iter()
                .filter(|t| t.buildable && t.tier == tier && t.layer == layer)
                .count()
        };
        // The commander is the only type outside the roster, and the only
        // one with income or storage.
        let outside: Vec<_> = UNIT_TYPES.iter().filter(|t| !t.buildable).collect();
        assert_eq!(outside, [UnitTypeId::COMMANDER.def()]);
        for t in &UNIT_TYPES {
            let gives = t.mass_income + t.energy_income + t.mass_storage + t.energy_storage;
            assert_eq!(gives > 0.0, !t.buildable, "{}", t.name);
        }
        assert_eq!(Faction::Bastion.units().count(), 22);
        let c = UnitTypeId::COMMANDER.def();
        assert_eq!(c.clearance, crate::nav::MAX_CLEARANCE);
        assert!(c.build_rate >= 10.0 * UnitTypeId::ENGINEER_T1.def().build_rate);
        assert!(c.health >= 2.0 * UnitTypeId::ASSAULT_WALKER.def().health);
        assert_eq!(
            [1, 2, 3].map(|t| (count(t, Layer::Land), count(t, Layer::Air))),
            [(5, 3), (4, 2), (5, 3)]
        );
        // Tier 4 units come from sites, not factories, and cannot board.
        for id in (0..UNIT_TYPES.len() as u8).map(UnitTypeId) {
            let t = id.def();
            assert_eq!(id.assembly_site().is_some(), t.tier == EXPERIMENTAL_TIER);
            if t.tier == EXPERIMENTAL_TIER {
                assert!(t.buildable && !t.factory_built() && t.cargo_slots() == 0);
            }
        }
        // Mobile anti-air cannot hit ground units.
        for id in [
            UnitTypeId::MOBILE_AA,
            UnitTypeId::MOBILE_FLAK,
            UnitTypeId::HEAVY_AA,
        ] {
            let t = id.def();
            assert!(t.weapons.iter().all(|w| !w.targets.hits(Layer::Land)));
        }
        // Artillery and missiles outrange every direct-fire weapon that
        // factories build but the sniper's.
        let direct = UNIT_TYPES
            .iter()
            .filter(|t| t.factory_built() && t.name != "sniper")
            .flat_map(|t| t.weapons)
            .filter(|w| w.kind == WeaponKind::Direct && w.targets.hits(Layer::Land))
            .map(|w| w.range)
            .fold(0.0, f32::max);
        for id in [
            UnitTypeId::LIGHT_ARTILLERY,
            UnitTypeId::MISSILE_LAUNCHER,
            UnitTypeId::HEAVY_ARTILLERY,
        ] {
            assert!(id.def().weapons[0].range > 2.0 * direct);
        }
        let sniper = &UnitTypeId::SNIPER.def().weapons[0];
        assert!(sniper.range > 2.0 * direct && sniper.reload >= 5.0);
    }

    #[test]
    fn vision_fits_the_weapons() {
        for t in &UNIT_TYPES {
            assert!(t.vision > 0.0 && t.radar >= 0.0, "{}", t.name);
            for w in t.weapons {
                if matches!(w.kind, WeaponKind::Direct | WeaponKind::Instant { .. }) {
                    // A little beyond direct-fire range, so targets at the
                    // edge of range are seen.
                    assert!(t.vision >= w.range + 20.0, "{}", t.name);
                    // Only scouts see far beyond their guns.
                    if t.name != "scout" {
                        assert!(t.vision <= 2.0 * w.range.max(160.0), "{}", t.name);
                    }
                }
                if w.fires_on_radar() && w.targets.hits(Layer::Land) {
                    assert!(t.vision < w.range, "{} relies on others", t.name);
                }
            }
        }
        let widest = |layer| {
            UNIT_TYPES
                .iter()
                .filter(|t| t.layer == layer)
                .max_by(|a, b| a.vision.total_cmp(&b.vision))
                .map(|t| t.name)
        };
        assert_eq!(widest(Layer::Air), Some("air scout"));
        let scout = UnitTypeId::SCOUT.def();
        let snipers = UnitTypeId::SNIPER.def().vision;
        assert!(
            UNIT_TYPES
                .iter()
                .filter(|t| t.layer == Layer::Land && t.name != "sniper")
                .all(|t| t.vision <= scout.vision)
        );
        assert!(snipers > scout.vision);
        assert!(scout.radar > scout.vision);
        assert_eq!(
            UNIT_TYPES.iter().filter(|t| t.radar > 0.0).count(),
            1,
            "only the land scout carries radar"
        );
    }

    /// Every tier 4 type comes from an assembly site, except those that
    /// other units fuse into, which nothing can build. No lower tier has a
    /// site, and none of them can board a transport.
    #[test]
    fn tier_4_comes_from_a_site_or_from_fusing() {
        for id in (0..UNIT_TYPES.len() as u8).map(UnitTypeId) {
            let t = id.def();
            let fused = UNIT_TYPES.iter().any(|f| f.fuses_into == Some(id));
            assert!(!(fused && t.buildable), "{}", t.name);
            let site = id.assembly_site().is_some();
            assert_eq!(site, t.tier == EXPERIMENTAL_TIER && !fused, "{}", t.name);
            if t.tier == EXPERIMENTAL_TIER {
                assert!(!t.factory_built() && t.cargo_slots() == 0, "{}", t.name);
            }
        }
    }

    #[test]
    fn higher_tiers_give_more_combat_value_per_mass() {
        let value = |id: UnitTypeId| id.def().combat_value_per_mass();
        let lines = [
            [
                UnitTypeId::LIGHT_TANK,
                UnitTypeId::MAIN_BATTLE_TANK,
                UnitTypeId::ASSAULT_WALKER,
            ],
            [
                UnitTypeId::MOBILE_AA,
                UnitTypeId::MOBILE_FLAK,
                UnitTypeId::HEAVY_AA,
            ],
            [
                UnitTypeId::LIGHT_ARTILLERY,
                UnitTypeId::MISSILE_LAUNCHER,
                UnitTypeId::HEAVY_ARTILLERY,
            ],
        ];
        for [t1, t2, t3] in lines {
            let (r2, r3) = (value(t2) / value(t1), value(t3) / value(t1));
            assert!((1.2..1.4).contains(&r2), "{}: {r2}", t2.def().name);
            assert!((1.6..1.8).contains(&r3), "{}: {r3}", t3.def().name);
        }
        let r = value(UnitTypeId::AIR_SUPERIORITY) / value(UnitTypeId::INTERCEPTOR);
        assert!((1.6..1.8).contains(&r), "fighters: {r}");
        let r = value(UnitTypeId::STRATEGIC_BOMBER) / value(UnitTypeId::LIGHT_BOMBER);
        assert!((1.6..1.8).contains(&r), "bombers: {r}");
        let r = value(UnitTypeId::HEAVY_GUNSHIP) / value(UnitTypeId::GUNSHIP);
        assert!((1.2..1.4).contains(&r), "gunships: {r}");
        // Tier 4 is worth about 2× T1, a shield counted as health and
        // weapons that hit only aircraft left out.
        let light = value(UnitTypeId::LIGHT_TANK);
        for t in UNIT_TYPES.iter().filter(|t| t.tier == EXPERIMENTAL_TIER) {
            // Brood's numbers are measured against its own T1.
            let light = match t.faction {
                Some(Faction::Brood) => value(UnitTypeId::RAIDER),
                _ => light,
            };
            let ground: f32 = (t.weapons.iter())
                .filter(|w| w.targets.hits(Layer::Land))
                .map(|w| match w.kind {
                    // A slug pierces: 15 hits are three files of a
                    // formation of 25, which a test in tests/lattice.rs
                    // checks.
                    WeaponKind::Slug => 15.0 * w.dps(),
                    _ => w.dps(),
                })
                .sum();
            let toughness = t.health + t.shield.map_or(0.0, |s| s.health);
            let r = (toughness * ground).sqrt() / t.mass / light;
            assert!((1.85..2.15).contains(&r), "{}: {r}", t.name);
        }
    }
}
