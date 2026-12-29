//! Bastion's strategy: the shared economy and army layers, and the focus
//! of the power grid.
//!
//! The grid's focus follows the situation: shields while one is badly
//! damaged, guns while enemies are in reach of a turret, else factories if
//! the mass store is full, since only then can they build faster. With
//! mass short, long-range guns with something to fire at get the surplus.
//! Each reason to hold a focus is weaker than the reason to take it, and
//! the focus in force is in the snapshot, so a situation on the edge does
//! not switch it to and fro.

use sim::{CommandKind, GridFocus, OwnStructureInfo, ShieldState, Vec2, Weapon};

use super::{Brain, LANE_CELLS};
use crate::snapshot::Snapshot;

/// Shields get the grid once one falls below this share of its health,
/// and keep it until all are above the second.
const SHIELD_HURT: f32 = 0.5;
const SHIELD_HEALED: f32 = 0.9;
/// Guns get the grid once an armed enemy is within a turret's range and
/// this many metres, and keep it until none is within the second.
const NEAR_M: f32 = 50.0;
const GONE_M: f32 = 250.0;
/// Weapons with a longer range than this are long-range guns, which fire
/// on structures far from home.
const TURRET_RANGE_M: f32 = 2_000.0;
/// Factories are worth the grid from this share of the mass store, and
/// down to the second once they have it.
const MASS_FULL: f32 = 0.95;
const MASS_DOWN: f32 = 0.7;

pub(super) fn plan(b: &mut Brain) {
    b.lane = LANE_CELLS;
    b.economy();
    b.army();
    if let Some(focus) = new_focus(b.s) {
        b.push(CommandKind::SetGridFocus { focus });
    }
}

/// The focus to change to, if any. `None` too for a player whose faction
/// has no grid, and while a change is on its way.
fn new_focus(s: &Snapshot) -> Option<GridFocus> {
    let now = s.power_grid?.focus;
    let pending = |c: &sim::Command| matches!(c.kind, CommandKind::SetGridFocus { .. });
    if s.pending.iter().any(pending) {
        return None;
    }
    let want = wanted(s, now);
    (want != now).then_some(want)
}

/// The focus the situation calls for, with `now` in force.
fn wanted(s: &Snapshot, now: GridFocus) -> GridFocus {
    if shield_hurt(s, now == GridFocus::Shields) {
        return GridFocus::Shields;
    }
    let margin = if now == GridFocus::Guns {
        GONE_M
    } else {
        NEAR_M
    };
    if turret_threatened(s, margin) {
        return GridFocus::Guns;
    }
    let bar = if now == GridFocus::Factories {
        MASS_DOWN
    } else {
        MASS_FULL
    };
    let e = &s.economy;
    if e.mass < bar * e.mass_capacity && long_gun_has_work(s) {
        return GridFocus::Guns;
    }
    GridFocus::Factories
}

/// Whether a shield that is up needs the grid. One that is down cannot
/// use it.
fn shield_hurt(s: &Snapshot, now: bool) -> bool {
    let bar = if now { SHIELD_HEALED } else { SHIELD_HURT };
    let hurt = |sh: ShieldState, health: f32| sh.is_up() && sh.hp < bar * health;
    let generators = s.structures.iter().any(|x| {
        let def = x.info.stype.def().shield;
        def.is_some_and(|d| x.info.build >= 1.0 && hurt(x.info.shield, d.health))
    });
    generators
        || s.units.iter().any(|u| {
            let def = u.info.unit_type.def().shield;
            def.is_some_and(|d| hurt(u.info.shield, d.health))
        })
}

/// The finished guns with their centres: turrets, or long-range guns.
fn guns(s: &Snapshot, long: bool) -> impl Iterator<Item = (Vec2, &'static Weapon)> + '_ {
    let finished = |x: &&OwnStructureInfo| x.info.build >= 1.0;
    s.structures.iter().filter(finished).flat_map(move |x| {
        let at = x.info.footprint.centre();
        let weapons = x.info.stype.def().weapons.iter();
        weapons
            .filter(move |w| (w.range > TURRET_RANGE_M) == long)
            .map(move |w| (at, w))
    })
}

/// Whether an armed enemy in vision is within `margin` of the range of a
/// turret that can hit it.
fn turret_threatened(s: &Snapshot, margin: f32) -> bool {
    let armed = |u: &&sim::UnitInfo| !u.unit_type.def().weapons.is_empty();
    s.enemy_units.iter().filter(armed).any(|u| {
        let layer = u.unit_type.def().layer;
        guns(s, false)
            .any(|(at, w)| w.targets.hits(layer) && (u.pos.xy() - at).length() < w.range + margin)
    })
}

/// Whether a long-range gun has a known enemy structure in range.
fn long_gun_has_work(s: &Snapshot) -> bool {
    let seen = s.enemy_structures.iter().map(|x| x.footprint.centre());
    let known = seen.chain(s.ghosts.iter().map(|g| g.footprint.centre()));
    let targets: Vec<Vec2> = known.collect();
    guns(s, true).any(|(at, w)| {
        let in_band = |d: f32| d >= w.min_range && d <= w.range;
        targets.iter().any(|&t| in_band((t - at).length()))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::{Command, Faction, Heightmap, MapInfo, Sim, StructureTypeId as S, UnitTypeId as U};

    use super::*;
    use crate::snapshot::MapData;

    /// Player 0's view of a base with a shield generator, a T2 point
    /// defence and a long-range gun, with an enemy tank in vision, far
    /// from the turret, and no known enemy structure. The mass store is
    /// full.
    fn quiet(faction: Faction) -> Snapshot {
        let info = MapInfo {
            starts: vec![Vec2::new(500.0, 500.0), Vec2::new(3_500.0, 3_500.0)],
            deposits: Vec::new(),
        };
        let map = Arc::new(Heightmap::flat(401, 401));
        let mut sim = Sim::with_map(1, map, Arc::new(info));
        sim.set_faction(0, faction);
        let unit = |unit_type, x, y| CommandKind::DebugSpawn {
            pos: Vec2::new(x, y),
            unit_type,
        };
        let structure = |structure_type, x, y| CommandKind::DebugStructure {
            structure_type,
            pos: Vec2::new(x, y),
        };
        let kinds = [
            (0, unit(U::COMMANDER, 500.0, 500.0)),
            (1, unit(U::COMMANDER, 3_500.0, 3_500.0)),
            (0, unit(U::LIGHT_TANK, 1_990.0, 2_000.0)),
            (1, unit(U::LIGHT_TANK, 2_000.0, 2_000.0)),
            (0, structure(S::SHIELD_GENERATOR, 700.0, 500.0)),
            (0, structure(S::POINT_DEFENCE_T2, 1_000.0, 1_000.0)),
            (0, structure(S::ARTILLERY_T3, 500.0, 700.0)),
        ];
        for (seq, (player, kind)) in kinds.into_iter().enumerate() {
            let (tick, seq) = (0, seq as u32);
            sim.insert_command(Command {
                tick,
                player,
                seq,
                kind,
            })
            .unwrap();
        }
        for _ in 0..6 {
            sim.tick();
        }
        let view = sim.view_for(0);
        let mut s = Snapshot::capture(&view, Arc::new(MapData::from_view(&view)));
        // Lattice starts with a free hub.
        let hub = usize::from(faction == Faction::Lattice);
        assert_eq!(s.structures.len(), 3 + hub);
        assert_eq!(s.enemy_units.len(), 1);
        s.economy.mass = s.economy.mass_capacity;
        for x in &mut s.structures {
            if let Some(d) = x.info.stype.def().shield {
                x.info.shield.hp = d.health;
                x.info.shield.down = 0;
            }
        }
        s
    }

    fn turret(s: &Snapshot) -> (Vec2, f32) {
        let (at, w) = guns(s, false).next().unwrap();
        (at, w.range)
    }

    /// Puts the enemy tank `gap` metres beyond the turret's range.
    fn tank_at(s: &mut Snapshot, gap: f32) {
        let (at, range) = turret(s);
        s.enemy_units[0].pos.x = at.x + range + gap;
        s.enemy_units[0].pos.y = at.y;
    }

    fn shield_at(s: &mut Snapshot, share: f32) {
        for x in &mut s.structures {
            if let Some(d) = x.info.stype.def().shield {
                x.info.shield.hp = share * d.health;
            }
        }
    }

    /// What the AI does with the grid, taking the change into force.
    fn step(s: &mut Snapshot) -> GridFocus {
        if let Some(f) = new_focus(s) {
            s.power_grid.as_mut().unwrap().focus = f;
            assert_eq!(new_focus(s), None, "{f:?} holds");
        }
        s.power_grid.unwrap().focus
    }

    #[test]
    fn the_grid_follows_the_situation() {
        let mut s = quiet(Faction::Bastion);
        assert_eq!(step(&mut s), GridFocus::Factories);
        tank_at(&mut s, 20.0);
        assert_eq!(step(&mut s), GridFocus::Guns);
        shield_at(&mut s, 0.3);
        assert_eq!(step(&mut s), GridFocus::Shields);
        // A shield that is down cannot use the grid.
        shield_at(&mut s, 0.0);
        assert_eq!(step(&mut s), GridFocus::Guns);
        shield_at(&mut s, 1.0);
        tank_at(&mut s, 2_000.0);
        assert_eq!(step(&mut s), GridFocus::Factories);
        // Short of mass, a long-range gun has the better use for it.
        s.economy.mass = 0.0;
        assert_eq!(step(&mut s), GridFocus::Factories);
        let mut target = s.structures[0].info;
        target.owner = 1;
        let far = Vec2::new(3_500.0, 3_500.0);
        target.footprint = s.map.site(target.stype, far).unwrap();
        s.enemy_structures.push(target);
        assert_eq!(step(&mut s), GridFocus::Guns);
    }

    /// Each value that moves to and fro across a threshold changes the
    /// focus once.
    #[test]
    fn the_focus_does_not_flap() {
        type Wobble = fn(&mut Snapshot, f32);
        let cases: [(Wobble, [f32; 2]); 3] = [
            (tank_at, [40.0, 60.0]),
            (shield_at, [0.45, 0.55]),
            (
                |s, m| s.economy.mass = m * s.economy.mass_capacity,
                [0.9, 1.0],
            ),
        ];
        for (k, (set, values)) in cases.into_iter().enumerate() {
            let mut s = quiet(Faction::Bastion);
            let mut target = s.structures[0].info;
            target.owner = 1;
            let far = Vec2::new(3_500.0, 3_500.0);
            target.footprint = s.map.site(target.stype, far).unwrap();
            s.enemy_structures.push(target);
            let mut seen = Vec::new();
            for t in 0..20 {
                set(&mut s, values[t % 2]);
                seen.push(step(&mut s));
            }
            seen.dedup();
            assert!(seen.len() <= 2, "case {k}: {seen:?}");
        }
    }

    #[test]
    fn one_change_at_a_time_and_none_without_a_grid() {
        let mut s = quiet(Faction::Bastion);
        assert!(crate::think(&s).contains(&CommandKind::SetGridFocus {
            focus: GridFocus::Factories
        }));
        s.pending.push(Command {
            tick: s.tick + 5,
            player: 0,
            seq: 0,
            kind: CommandKind::SetGridFocus {
                focus: GridFocus::Guns,
            },
        });
        assert_eq!(new_focus(&s), None);
        // Another faction may play by this strategy, without a grid.
        assert_eq!(new_focus(&quiet(Faction::Lattice)), None);
    }
}
