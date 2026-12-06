//! Placeholder movement: straight to the target at the unit's speed, on
//! the terrain surface.

use std::sync::Arc;

use sim::{Command, CommandKind, Heightmap, Sim, TICK_SECONDS, Vec2};

fn sim_with_unit(start: Vec2) -> Sim {
    let map = Arc::new(Heightmap::generate_test_map(3, 101, 101));
    let mut sim = Sim::new(3, map);
    sim.insert_command(Command {
        tick: 0,
        player: 2,
        seq: 0,
        kind: CommandKind::DebugSpawn { pos: start },
    })
    .unwrap();
    sim.tick();
    sim
}

#[test]
fn moves_to_target_on_terrain() {
    let mut sim = sim_with_unit(Vec2::new(100.0, 100.0));
    let h = sim.units().handle_at(0);
    let speed = sim.units().speeds()[0];
    let target = Vec2::new(400.0, 500.0);
    sim.insert_command(Command {
        tick: 1,
        player: 2,
        seq: 0,
        kind: CommandKind::Move {
            units: vec![h],
            target,
        },
    })
    .unwrap();

    let distance = (target - Vec2::new(100.0, 100.0)).length();
    let ticks = (distance / (speed * TICK_SECONDS)) as u32 + 1;
    for _ in 0..ticks - 1 {
        sim.tick();
        let u = sim.units();
        let p = u.positions()[0];
        assert_eq!(p.z, sim.heightmap().sample(p.xy()));
        let step = (p.xy() - u.prev_positions()[0].xy()).length();
        assert!((step - speed * TICK_SECONDS).abs() < 1e-3, "step {step}");
        assert!(u.targets()[0].is_some());
    }
    sim.tick();
    let u = sim.units();
    assert_eq!(u.positions()[0].xy(), target);
    assert_eq!(u.targets()[0], None, "target clears on arrival");
    let heading = u.headings()[0];
    assert!((heading - libm::atan2f(400.0, 300.0)).abs() < 1e-4);
}

#[test]
fn ignores_foreign_and_stale_handles() {
    let mut sim = sim_with_unit(Vec2::new(50.0, 50.0));
    let h = sim.units().handle_at(0);
    let stale = sim::UnitHandle {
        generation: h.generation + 1,
        ..h
    };
    let cmds = [
        // Another player's order.
        (
            3,
            CommandKind::Move {
                units: vec![h],
                target: Vec2::new(0.0, 0.0),
            },
        ),
        (3, CommandKind::DebugKill { units: vec![h] }),
        // Stale and unknown handles, and a non-finite target.
        (
            2,
            CommandKind::Move {
                units: vec![
                    stale,
                    sim::UnitHandle {
                        index: 99,
                        generation: 0,
                    },
                ],
                target: Vec2::new(0.0, 0.0),
            },
        ),
        (
            2,
            CommandKind::Move {
                units: vec![h],
                target: Vec2::new(f32::NAN, 0.0),
            },
        ),
        (2, CommandKind::DebugKill { units: vec![stale] }),
        (
            2,
            CommandKind::DebugSpawn {
                pos: Vec2::new(f32::INFINITY, 0.0),
            },
        ),
    ];
    for (seq, (player, kind)) in cmds.into_iter().enumerate() {
        sim.insert_command(Command {
            tick: 1,
            player,
            seq: seq as u32,
            kind,
        })
        .unwrap();
    }
    sim.tick();
    assert_eq!(sim.units().len(), 1);
    assert_eq!(sim.units().targets()[0], None);
    sim.check_invariants().unwrap();
}

#[test]
fn clamps_targets_and_refuses_late_commands() {
    let mut sim = sim_with_unit(Vec2::new(-500.0, 1e9));
    let extent = sim.heightmap().extent();
    assert_eq!(sim.units().positions()[0].xy(), Vec2::new(0.0, extent.y));
    let h = sim.units().handle_at(0);
    sim.insert_command(Command {
        tick: 1,
        player: 2,
        seq: 0,
        kind: CommandKind::Move {
            units: vec![h],
            target: Vec2::new(1e6, -1e6),
        },
    })
    .unwrap();
    sim.tick();
    assert_eq!(sim.units().targets()[0], Some(Vec2::new(extent.x, 0.0)));
    let late = Command {
        tick: 0,
        player: 2,
        seq: 1,
        kind: CommandKind::DebugSpawn { pos: Vec2::ZERO },
    };
    assert!(sim.insert_command(late).is_err());
}
