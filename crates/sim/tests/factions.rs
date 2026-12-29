//! Factions in the match: setup, what each may build, and views.

use std::sync::Arc;

use sim::{
    Command, CommandKind, Faction, Heightmap, MapInfo, STRUCTURE_TYPES, Sim, StructureHandle,
    StructureKind, StructureTypeId, UNIT_TYPES, UnitHandle, UnitTypeId, Vec2,
};

const DEPOSIT: Vec2 = Vec2::new(600.0, 1_800.0);

/// Player 0 on a flat map with one deposit.
fn flat(faction: Faction) -> Sim {
    let info = MapInfo {
        starts: vec![Vec2::new(1_000.0, 1_000.0)],
        deposits: vec![DEPOSIT],
    };
    let mut sim = Sim::new_match(1, Arc::new(Heightmap::flat(301, 301)), Arc::new(info), 1);
    sim.set_faction(0, faction);
    sim
}

fn run(sim: &mut Sim, kinds: Vec<CommandKind>) {
    for (seq, kind) in kinds.into_iter().enumerate() {
        sim.insert_command(Command {
            tick: sim.current_tick(),
            player: 0,
            seq: seq as u32,
            kind,
        })
        .unwrap();
    }
    sim.tick();
}

fn structures(sim: &Sim, of: impl Fn(StructureTypeId) -> bool) -> Vec<StructureHandle> {
    let s = sim.structures();
    (0..s.len())
        .filter(|&j| of(s.types()[j]))
        .map(|j| s.handle_at(j))
        .collect()
}

#[test]
fn factions_are_set_before_the_first_tick() {
    let mut sim = flat(Faction::Lattice);
    assert_eq!(sim.faction(0), Faction::Lattice);
    assert_eq!(sim.faction(1), Faction::Bastion, "the default");
    sim.set_faction(1, Faction::Brood);
    sim.set_faction(200, Faction::Brood);
    assert_eq!(sim.faction(200), Faction::Bastion);
    sim.tick();
    sim.set_faction(0, Faction::Brood);
    assert_eq!(sim.faction(0), Faction::Lattice);
    // Every player sees every faction.
    for p in 0..2 {
        let view = sim.view_for(p);
        assert_eq!(view.factions().get(0), Faction::Lattice);
        assert_eq!(view.factions().get(1), Faction::Brood);
    }
    let hash = |f| flat(f).state_hash();
    assert_ne!(hash(Faction::Bastion), hash(Faction::Brood));
    assert_ne!(hash(Faction::Brood), hash(Faction::Lattice));
    assert_eq!(sim.mechanic_uses(0), 0);
}

/// Factories queue a type if, and only if, it is their owner's faction's.
#[test]
fn factories_queue_only_their_factions_units() {
    for f in Faction::ALL {
        let mut sim = flat(f);
        let factory = |t, x| CommandKind::DebugStructure {
            structure_type: t,
            pos: Vec2::new(x, 1_500.0),
        };
        run(
            &mut sim,
            vec![
                factory(StructureTypeId::LAND_FACTORY_T3, 800.0),
                factory(StructureTypeId::AIR_FACTORY_T3, 1_100.0),
            ],
        );
        let factories = structures(&sim, |t| t.def().kind.is_factory());
        assert_eq!(factories.len(), 2);
        for k in 0..UNIT_TYPES.len() as u8 {
            let unit_type = UnitTypeId(k);
            run(
                &mut sim,
                vec![
                    CommandKind::Cancel {
                        structures: factories.clone(),
                    },
                    CommandKind::QueueUnits {
                        factories: factories.clone(),
                        unit_type,
                        count: 1,
                    },
                ],
            );
            let s = sim.structures();
            let queued = s.factories().iter().any(|x| x.current == Some(unit_type));
            let expected = unit_type.def().factory_built() && f.has_unit(unit_type);
            assert_eq!(queued, expected, "{f:?} {}", unit_type.def().name);
            assert!(
                sim.factory_groups()
                    .as_slice()
                    .iter()
                    .all(|g| g.queue.is_empty())
            );
        }
    }
}

/// Engineers take a build order, and structures upgrade, only to a type
/// of their owner's faction.
#[test]
fn players_build_only_their_factions_structures() {
    for f in Faction::ALL {
        for k in 1..STRUCTURE_TYPES.len() as u8 {
            let t = StructureTypeId(k);
            let mut sim = flat(f);
            let pos = if t.def().kind == StructureKind::MassExtractor {
                DEPOSIT
            } else {
                Vec2::new(1_000.0, 1_500.0)
            };
            run(
                &mut sim,
                vec![CommandKind::DebugSpawn {
                    pos: Vec2::new(1_000.0, 1_300.0),
                    unit_type: UnitTypeId::ENGINEER_T3,
                }],
            );
            let u = sim.units();
            let i = (0..u.len())
                .find(|&i| !u.types()[i].is_commander())
                .unwrap();
            let engineer: UnitHandle = u.handle_at(i);
            // A site that must stand by track goes by the free hub.
            let railed = t.def().assembles.is_some_and(|u| u.def().rail_bound);
            let hub = sim.structures().footprints().first().map(|f| f.centre());
            let pos = match hub {
                Some(hub) if railed => hub + Vec2::new(55.0, 0.0),
                _ => pos,
            };
            run(
                &mut sim,
                vec![CommandKind::Build {
                    units: vec![engineer],
                    structure_type: t,
                    pos,
                    queue: false,
                }],
            );
            let i = sim.units().dense_index(engineer).unwrap();
            let name = t.def().name;
            assert_eq!(
                !sim.units().work()[i].is_idle(),
                t.def().buildable && f.has_structure(t),
                "{f:?} {name}"
            );

            let Some(to) = t.def().upgrade_to else {
                continue;
            };
            let mut sim = flat(f);
            run(
                &mut sim,
                vec![CommandKind::DebugStructure {
                    structure_type: t,
                    pos,
                }],
            );
            // Lattice starts with a hub, which is not the one placed here.
            let structures = structures(&sim, |x| x.def().kind != StructureKind::RailHub);
            assert_eq!(structures.len(), 1, "{name}");
            let j = sim.structures().dense_index(structures[0]).unwrap();
            run(&mut sim, vec![CommandKind::Upgrade { structures }]);
            assert_eq!(
                sim.structures().upgrades()[j].is_some(),
                f.has_structure(to),
                "{f:?} {name}"
            );
        }
    }
}
