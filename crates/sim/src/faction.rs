//! Factions: which one each player has, and which types it may build.
//!
//! Each player has one faction for the whole match, set before the first
//! tick with [`Sim::set_faction`]; everyone starts as Bastion. Every
//! player may know every other player's faction.
//!
//! Each unit and structure type names the faction it belongs to, or none
//! if every faction shares it, as with the commander. Orders to build,
//! queue or upgrade to another faction's type are ignored. The mechanics
//! of each faction live in a module of its own: [`crate::bastion`],
//! [`crate::brood`] and [`crate::lattice`].

use crate::codec::{persist_enum, persist_struct};
use crate::economy::MAX_PLAYERS;
use crate::hash::StateHasher;
use crate::sim::Sim;
use crate::structure_types::StructureTypeId;
use crate::unit_types::UnitTypeId;

/// A player's faction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Faction {
    #[default]
    Bastion,
    Brood,
    Lattice,
}
persist_enum!(Faction { 0 => Bastion {}, 1 => Brood {}, 2 => Lattice {} });

impl Faction {
    pub const ALL: [Self; 3] = [Self::Bastion, Self::Brood, Self::Lattice];

    /// The name in lower case, as options and reports write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bastion => "bastion",
            Self::Brood => "brood",
            Self::Lattice => "lattice",
        }
    }

    /// The faction of a lower-case name.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }

    /// Reads a `--factions` value: comma-separated names, one per player.
    pub fn parse_list(s: &str) -> Option<Vec<Self>> {
        s.split(',').map(Self::parse).collect()
    }

    /// Player `p`'s faction from a `--factions` list: the last entry
    /// repeats, and an empty list gives the default.
    pub fn of_list(list: &[Self], p: usize) -> Self {
        list.get(p).or(list.last()).copied().unwrap_or_default()
    }

    /// Whether a type that belongs to `owner` is open to this faction.
    fn may_use(self, owner: Option<Self>) -> bool {
        owner.is_none_or(|f| f == self)
    }

    /// Whether the unit type is this faction's, or shared by all.
    pub fn has_unit(self, t: UnitTypeId) -> bool {
        t.get().is_some_and(|d| self.may_use(d.faction))
    }

    /// Whether the structure type is this faction's, or shared by all.
    pub fn has_structure(self, t: StructureTypeId) -> bool {
        t.get().is_some_and(|d| self.may_use(d.faction))
    }

    /// The units this faction's factories build, in table order.
    pub fn units(self) -> impl Iterator<Item = UnitTypeId> {
        UnitTypeId::roster().filter(move |&t| self.has_unit(t))
    }

    /// The structures this faction's engineers build, in menu order.
    pub fn structures(self) -> impl Iterator<Item = StructureTypeId> {
        StructureTypeId::buildable().filter(move |&t| self.has_structure(t))
    }
}

/// Every player's faction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Factions(pub(crate) [Faction; MAX_PLAYERS]);
persist_struct!(Factions { 0 });

impl Factions {
    /// Player `p`'s faction; the default past [`MAX_PLAYERS`].
    pub fn get(&self, p: u8) -> Faction {
        self.0.get(usize::from(p)).copied().unwrap_or_default()
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        for &f in &self.0 {
            h.write_u8(f as u8);
        }
    }
}

impl Sim {
    /// Sets player `p`'s faction. Part of the match setup, like the seed:
    /// ignored once the first tick has run, and for a player past
    /// [`MAX_PLAYERS`].
    pub fn set_faction(&mut self, p: u8, faction: Faction) {
        if self.tick == 0
            && let Some(f) = self.factions.0.get_mut(usize::from(p))
        {
            *f = faction;
        }
    }

    /// Sets the factions of the first `players` players from a
    /// `--factions` list, as [`Faction::of_list`] reads it.
    pub fn set_factions(&mut self, players: usize, list: &[Faction]) {
        for p in 0..players.min(MAX_PLAYERS) {
            self.set_faction(p as u8, Faction::of_list(list, p));
        }
    }

    /// Every player's faction.
    pub fn factions(&self) -> &Factions {
        &self.factions
    }

    /// Player `p`'s faction.
    pub fn faction(&self, p: u8) -> Faction {
        self.factions.get(p)
    }

    /// How often player `p` has used its faction's own mechanic, for
    /// reports; each faction's module says what it counts.
    pub fn mechanic_uses(&self, p: u8) -> u64 {
        match self.faction(p) {
            Faction::Bastion => self.bastion.uses(p),
            Faction::Brood => self.brood.uses(p),
            Faction::Lattice => self.lattice.uses(p),
        }
    }

    /// Checks loaded state: nobody builds another faction's types, and
    /// each faction's own state is sound.
    pub(crate) fn validate_factions(&self) -> Result<(), String> {
        let s = &self.structures;
        for j in 0..s.len() {
            let f = self.faction(s.owner[j]);
            let next = s.upgrade[j].and(s.stype[j].def().upgrade_to);
            if s.factory[j].current.is_some_and(|t| !f.has_unit(t))
                || next.is_some_and(|t| !f.has_structure(t))
            {
                return Err(format!("structure {j} builds another faction's type"));
            }
        }
        for g in &self.factory_groups.list {
            let f = self.faction(g.owner);
            if !g.queue.iter().all(|&t| f.has_unit(t)) {
                return Err(format!(
                    "factory group {} queues another faction's type",
                    g.id
                ));
            }
        }
        for (i, w) in self.units.work.iter().enumerate() {
            let f = self.faction(self.units.owner[i]);
            if w.jobs.iter().any(|j| {
                matches!(*j, crate::engineers::Job::Build { stype, .. } if !f.has_structure(stype))
            }) {
                return Err(format!("row {i} is to build another faction's type"));
            }
        }
        crate::bastion::validate(self)?;
        crate::brood::validate(self)?;
        crate::lattice::validate(self)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::commands::{Command, CommandKind};
    use crate::math::Vec2;
    use crate::save::{MapSpec, SaveInfo};
    use crate::structure_types::STRUCTURE_TYPES;
    use crate::unit_types::UNIT_TYPES;

    #[test]
    fn names_and_lists_parse() {
        for f in Faction::ALL {
            assert_eq!(Faction::parse(f.name()), Some(f));
        }
        assert_eq!(Faction::parse("Brood"), None);
        let list = Faction::parse_list("bastion,lattice").unwrap();
        let of = |p| Faction::of_list(&list, p);
        assert_eq!(
            [of(0), of(1), of(2)],
            [Faction::Bastion, Faction::Lattice, Faction::Lattice]
        );
        assert_eq!(Faction::of_list(&[], 1), Faction::Bastion);
        assert_eq!(Faction::parse_list(""), None);
        assert_eq!(Faction::parse_list("brood,"), None);
    }

    /// Upgrades stay within a faction, each faction can open a match, and
    /// types nobody owns are not for building.
    #[test]
    fn rosters_are_closed() {
        for t in &STRUCTURE_TYPES {
            if let Some(to) = t.upgrade_to {
                assert_eq!(to.def().faction, t.faction, "{}", t.name);
            }
            assert!(t.faction.is_some() || !t.buildable, "{}", t.name);
        }
        for t in &UNIT_TYPES {
            assert!(t.faction.is_some() || !t.buildable, "{}", t.name);
        }
        for f in Faction::ALL {
            assert!(f.has_unit(UnitTypeId::COMMANDER));
            assert!(f.units().any(|t| t.def().is_engineer()), "{f:?}");
            assert!(f.structures().any(|t| t.def().kind.is_factory()), "{f:?}");
        }
    }

    #[test]
    fn another_factions_types_are_closed() {
        for f in Faction::ALL {
            for owner in Faction::ALL {
                assert_eq!(f.may_use(Some(owner)), owner == f);
            }
            assert!(f.may_use(None));
            assert!(!f.has_unit(UnitTypeId(255)) && !f.has_structure(StructureTypeId(255)));
        }
    }

    const FACTIONS: [Faction; 3] = [Faction::Lattice, Faction::Brood, Faction::Bastion];

    /// Point `k` of the mixed match's track, from beside the first start
    /// towards the middle of the map.
    fn rail_node(start: Vec2, middle: Vec2, k: u8) -> Vec2 {
        let along = (middle - start) * (1.0 / (middle - start).length());
        start + along * (200.0 + 180.0 * f32::from(k))
    }

    /// A match with one player of each faction, each with a factory at
    /// work and a dozen units attacking the next player from near the
    /// middle of the map. Each player also uses its faction's mechanic:
    /// tanks ride, raiders fuse, and the grid routes surplus energy.
    fn mixed_match() -> Sim {
        let spec = MapSpec::Skirmish {
            seed: 5,
            samples: 201,
            players: 3,
        };
        let (map, info) = spec.build();
        let mut sim = Sim::new_match(5, Arc::new(map), Arc::new(info), 3);
        sim.set_map_spec(spec);
        sim.set_factions(3, &FACTIONS);
        let starts = sim.map_info().starts.clone();
        let middle = sim.heightmap.extent() * 0.5;
        let mut push = |tick, player: usize, seq, kind| {
            sim.insert_command(Command {
                tick,
                player: player as u8,
                seq,
                kind,
            })
            .unwrap();
        };
        for (p, &at) in starts.iter().enumerate() {
            let f = FACTIONS[p];
            let unit_type = f.units().find(|t| !t.def().weapons.is_empty()).unwrap();
            for k in 0..12u8 {
                let pos = middle + (at - middle) * 0.1 + Vec2::new(12.0 * f32::from(k), 0.0);
                push(
                    0,
                    p,
                    u32::from(k),
                    CommandKind::DebugSpawn { pos, unit_type },
                );
            }
            let structure_type = f
                .structures()
                .find(|t| t.def().kind.makes(unit_type.def().layer))
                .unwrap();
            for (k, d) in [(80.0, 80.0), (-80.0, 80.0), (80.0, -80.0), (-80.0, -80.0)]
                .into_iter()
                .enumerate()
            {
                let pos = at + Vec2::new(d.0, d.1);
                let kind = CommandKind::DebugStructure {
                    structure_type,
                    pos,
                };
                push(0, p, 20 + k as u32, kind);
            }
        }
        // Two hubs 540 m apart, joined by junctions, for Lattice to ride.
        for k in 0..4u8 {
            let kind = CommandKind::DebugStructure {
                structure_type: match k {
                    0 | 3 => StructureTypeId::LATTICE_HUB,
                    _ => StructureTypeId::LATTICE_JUNCTION,
                },
                pos: rail_node(starts[0], middle, k),
            };
            push(0, 0, 30 + u32::from(k), kind);
        }
        // A generator and a turret in the fight, for Bastion's surplus
        // energy to reload.
        let at = starts[2];
        let guns = [
            (
                StructureTypeId::ENERGY_GENERATOR_T3,
                at + (at - middle) * (150.0 / (at - middle).length()),
            ),
            (
                StructureTypeId::POINT_DEFENCE_T1,
                middle + (at - middle) * 0.2,
            ),
        ];
        for (k, (structure_type, pos)) in guns.into_iter().enumerate() {
            let kind = CommandKind::DebugStructure {
                structure_type,
                pos,
            };
            push(0, 2, 30 + k as u32, kind);
        }
        // Eight tanks beside the first hub, and eight raiders to fuse.
        for k in 0..8u8 {
            let at = rail_node(starts[0], middle, 0);
            let pos = at + Vec2::new(-42.0 + 12.0 * f32::from(k), 45.0);
            let unit_type = UnitTypeId::LATTICE_LINE_TANK;
            push(
                0,
                0,
                40 + u32::from(k),
                CommandKind::DebugSpawn { pos, unit_type },
            );
            let pos = starts[1] + Vec2::new(-42.0 + 12.0 * f32::from(k), 150.0);
            let unit_type = UnitTypeId::RAIDER;
            push(
                0,
                1,
                40 + u32::from(k),
                CommandKind::DebugSpawn { pos, unit_type },
            );
        }
        sim.tick();
        // The eight newest units of player `p`.
        let newest = |sim: &Sim, p: u8| -> Vec<_> {
            let u = &sim.units;
            let mut rows: Vec<_> = (0..u.len()).filter(|&i| u.owner[i] == p).collect();
            rows.sort_by_key(|&i| std::cmp::Reverse(u.id[i]));
            rows[..8].iter().map(|&i| u.handle_at(i)).collect()
        };
        let ride = CommandKind::Move {
            units: newest(&sim, 0),
            target: rail_node(starts[0], middle, 3),
        };
        let fuse = CommandKind::Fuse {
            units: newest(&sim, 1),
        };
        for (player, kind) in [(0, ride), (1, fuse)] {
            sim.insert_command(Command {
                tick: 1,
                player,
                seq: 9,
                kind,
            })
            .unwrap();
        }
        for (p, f) in FACTIONS.into_iter().enumerate() {
            let own = |o: &u8| usize::from(*o) == p;
            let units = (0..sim.units.len())
                .filter(|&i| own(&sim.units.owner[i]))
                .map(|i| sim.units.handle_at(i))
                .collect();
            let factories: Vec<_> = (0..sim.structures.len())
                .filter(|&j| own(&sim.structures.owner[j]))
                .map(|j| sim.structures.handle_at(j))
                .collect();
            assert!(!factories.is_empty(), "player {p} has a factory");
            let unit_type = f.units().find(|t| !t.def().weapons.is_empty()).unwrap();
            let target = starts[(p + 1) % 3];
            for (seq, kind) in [
                CommandKind::AttackMove { units, target },
                CommandKind::QueueUnits {
                    factories,
                    unit_type,
                    count: 3,
                },
            ]
            .into_iter()
            .enumerate()
            {
                let (tick, player, seq) = (1, p as u8, seq as u32);
                sim.insert_command(Command {
                    tick,
                    player,
                    seq,
                    kind,
                })
                .unwrap();
            }
        }
        sim
    }

    #[test]
    fn faction_state_survives_save_and_load() {
        let mut sim = mixed_match();
        while (0..3).any(|p| sim.mechanic_uses(p) == 0) {
            let uses = [0, 1, 2].map(|p| sim.mechanic_uses(p));
            assert!(sim.current_tick() < 1_000, "{uses:?}");
            sim.tick();
        }
        let uses = [0, 1, 2].map(|p| sim.mechanic_uses(p));
        let bytes = sim.save(&SaveInfo::default());
        let (mut back, _) = Sim::load(&bytes, None).expect("the save loads");
        assert_eq!(back.factions, sim.factions);
        assert_eq!([0, 1, 2].map(|p| back.faction(p)), FACTIONS);
        assert_eq!([0, 1, 2].map(|p| back.mechanic_uses(p)), uses);
        assert_eq!(
            (&back.bastion, &back.brood, &back.lattice),
            (&sim.bastion, &sim.brood, &sim.lattice)
        );
        for _ in 0..50 {
            assert_eq!(back.tick(), sim.tick());
        }
        // Each part of the state is hashed.
        let base = sim.state_hash();
        let changes: [fn(&mut Sim); 4] = [
            |s| s.factions.0[9] = Faction::Brood,
            |s| s.bastion.uses[2] += 1,
            |s| s.brood.uses[1] += 1,
            |s| s.lattice.uses[0] += 1,
        ];
        for change in changes {
            let mut other = sim.clone();
            change(&mut other);
            assert_ne!(other.state_hash(), base);
        }
    }

    /// A save in which a player has used another faction's mechanic is
    /// refused.
    #[test]
    fn foreign_faction_state_is_refused() {
        let load = |sim: &Sim| Sim::load(&sim.save(&SaveInfo::default()), Some(sim)).map(|_| ());
        let refused = |sim: &Sim, what: &str| {
            let e = load(sim).expect_err(what).to_string();
            assert!(e.contains(what), "{e}");
        };
        let sim = mixed_match();
        load(&sim).expect("the unchanged save loads");
        for (p, f) in FACTIONS.into_iter().enumerate() {
            let mut bad = sim.clone();
            match f {
                Faction::Bastion => bad.brood.uses[p] = 1,
                Faction::Brood => bad.lattice.uses[p] = 1,
                Faction::Lattice => bad.bastion.uses[p] = 1,
            }
            refused(&bad, "has used it");
        }
    }

    #[test]
    fn faction_hashes_match_across_thread_counts() {
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    let mut sim = mixed_match();
                    let hashes: Vec<u64> = (0..300).map(|_| sim.tick()).collect();
                    assert!(sim.stats().shots > 0, "the players fight");
                    assert!(sim.stats().produced > 0, "the factories work");
                    let uses = [0, 1, 2].map(|p| sim.mechanic_uses(p));
                    assert!(uses.iter().all(|&n| n > 0), "mechanics {uses:?}");
                    hashes
                })
        };
        let one = run(1);
        assert_eq!(one, run(3));
        assert_eq!(one, run(8));
    }
}
