//! The `--battle` scene: two forces of 8,000 roster units each on the demo
//! map, spawned facing each other across the map centre and sent through
//! each other with attack-move orders. It is the frame benchmark's load,
//! and shows the effects at their busiest.

use std::sync::Arc;

use ai::{AiDriver, Threads};
use sim::rng::rand_f32;
use sim::{
    Command, CommandKind, MapSpec, Sim, UnitHandle, UnitTypeId, Vec2, generate_skirmish_map,
};

use crate::{Driver, Game, MAP_SAMPLES, PlayerKind, SEED};

/// Units per side.
pub const UNITS_PER_SIDE: u32 = 8_000;
/// Width of each force's front, its depth and the gap between the forces,
/// in metres.
const FRONT_M: f32 = 3_000.0;
const DEPTH_M: f32 = 600.0;
const GAP_M: f32 = 400.0;
/// Units per attack-move group, which share a type.
const GROUP_SIZE: usize = 25;

/// Each force's mix, by spawn group: mostly line units, with artillery,
/// missiles, anti-air, walkers, snipers and one aircraft in eight.
const MIX: [UnitTypeId; 16] = [
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::LIGHT_TANK,
    UnitTypeId::MAIN_BATTLE_TANK,
    UnitTypeId::MAIN_BATTLE_TANK,
    UnitTypeId::SCOUT,
    UnitTypeId::LIGHT_ARTILLERY,
    UnitTypeId::MOBILE_AA,
    UnitTypeId::MISSILE_LAUNCHER,
    UnitTypeId::MOBILE_FLAK,
    UnitTypeId::ASSAULT_WALKER,
    UnitTypeId::HEAVY_ARTILLERY,
    UnitTypeId::SNIPER,
    UnitTypeId::INTERCEPTOR,
    UnitTypeId::GUNSHIP,
    UnitTypeId::LIGHT_BOMBER,
];

/// The battle, after its first tick: both forces spawned, and their
/// orders queued for the next tick.
pub fn game() -> Game {
    let (map, info) = generate_skirmish_map(SEED, MAP_SAMPLES, 2);
    let map = Arc::new(map);
    let extent = map.extent();
    let mut sim = Sim::new_match(SEED, map, Arc::new(info), 2);
    sim.set_map_spec(MapSpec::Skirmish {
        seed: SEED,
        samples: MAP_SAMPLES,
        players: 2,
    });
    let centre = extent * 0.5;
    let offset = GAP_M * 0.5 + DEPTH_M * 0.5;
    let sides = [
        centre - Vec2::new(offset, 0.0),
        centre + Vec2::new(offset, 0.0),
    ];
    let tick = sim.current_tick();
    for (p, &side) in sides.iter().enumerate() {
        for i in 0..UNITS_PER_SIDE {
            let e = (p as u64) << 32 | u64::from(i);
            let off = Vec2::new(
                (rand_f32(SEED, 0, e, 1) - 0.5) * DEPTH_M,
                (rand_f32(SEED, 0, e, 2) - 0.5) * FRONT_M,
            );
            sim.insert_command(Command {
                tick,
                player: p as u8,
                seq: i,
                kind: CommandKind::DebugSpawn {
                    pos: extent_clamp(side + off, extent),
                    unit_type: MIX[(i as usize / GROUP_SIZE) % MIX.len()],
                },
            })
            .expect("a command for the current tick");
        }
    }
    sim.tick();
    let tick = sim.current_tick();
    for (p, &side) in sides.iter().enumerate() {
        let u = sim.units();
        let mut rows: Vec<usize> = (0..u.len())
            .filter(|&i| usize::from(u.owners()[i]) == p && !u.types()[i].def().is_engineer())
            .filter(|&i| !u.types()[i].is_commander())
            .collect();
        rows.sort_by_key(|&i| (u.types()[i].0, u.ids()[i]));
        let handles: Vec<UnitHandle> = rows.iter().map(|&i| u.handle_at(i)).collect();
        let across = sides[1 - p] - side;
        for (g, group) in handles.chunks(GROUP_SIZE).enumerate() {
            let y = (rand_f32(SEED, tick, g as u64, 3) - 0.5) * FRONT_M;
            sim.insert_command(Command {
                tick,
                player: p as u8,
                seq: g as u32,
                kind: CommandKind::AttackMove {
                    units: group.to_vec(),
                    target: extent_clamp(side + across * 1.6 + Vec2::new(0.0, y), extent),
                },
            })
            .expect("a command for the current tick");
        }
    }
    let driver = Driver::Ai(AiDriver::new(&mut sim, &[], Threads::Inline));
    Game::with_driver(sim, 2, driver, vec![PlayerKind::Idle; 2])
}

fn extent_clamp(p: Vec2, extent: Vec2) -> Vec2 {
    p.clamp(Vec2::new(20.0, 20.0), extent - Vec2::new(20.0, 20.0))
}
