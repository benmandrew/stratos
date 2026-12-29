//! Strength: what a fight would cost, and when to leave one.
//!
//! A force's strength is the square root of its health times its damage
//! per second, so twice the units are twice the strength and, by
//! Lanchester's square law, win a fight against half as many with most of
//! them left. It counts only enemies the player knows of. An enemy the AI
//! has not scouted counts for nothing, and the fight itself then shows
//! whether to stay.

use std::collections::BTreeMap;

use sim::{
    CommandKind, Layer, OrderInfo, StructureTypeId, UnitHandle, UnitTypeId as U, Vec2, Weapon,
};

use super::Brain;
use super::army::{COMMANDER_PULL_M, DEFEND_RADIUS_M, Role, experimental, role};

/// Weapons that reach further than this bombard from their own base, and
/// are no part of a fight near them.
const FIGHT_REACH_M: f32 = 2_000.0;
/// A fight is judged for the units in one cell of this size together,
/// with the friends and the enemies this close to their middle.
const FIGHT_CELL_M: f32 = 400.0;
const FRIENDS_M: f32 = 500.0;
const FOES_M: f32 = 600.0;
/// Units leave a fight against a force this many times their strength.
const LEAVE_AT: f32 = 1.6;
/// Units nearer the staging point than this, or short of it, fall back to
/// the rally point.
const FALL_BACK_M: f32 = 700.0;

/// The health and the damage per second against land units of a force.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Force {
    health: f32,
    dps: f32,
    units: f32,
}

fn dps(weapons: &[Weapon]) -> f32 {
    let near = |w: &&Weapon| w.targets.hits(Layer::Land) && w.range <= FIGHT_REACH_M;
    weapons.iter().filter(near).map(Weapon::dps).sum()
}

impl Force {
    fn add(&mut self, health: f32, dps: f32) {
        self.health += health;
        self.dps += dps;
        self.units += 1.0;
    }

    /// Adds a unit, if it can hurt land units. Its personal shield counts
    /// as health.
    pub(super) fn add_unit(&mut self, t: U, health: f32) {
        let dps = dps(t.def().weapons);
        if dps > 0.0 {
            self.add(health, dps);
        }
    }

    fn add_structure(&mut self, t: StructureTypeId, health: f32) {
        let dps = dps(t.def().weapons);
        if dps > 0.0 {
            self.add(health, dps);
        }
    }

    pub(super) fn strength(&self) -> f32 {
        (self.health * self.dps).sqrt()
    }
}

/// An enemy structure in vision or remembered.
#[derive(Clone, Copy)]
pub(super) struct KnownStructure {
    pub stype: StructureTypeId,
    pub at: Vec2,
    pub health: f32,
    pub complete: bool,
}

impl Brain<'_> {
    /// The structures of standing enemies that the player sees or
    /// remembers.
    pub(super) fn known_structures(&self) -> impl Iterator<Item = KnownStructure> + '_ {
        let seen = (self.s.enemy_structures.iter())
            .map(|x| (x.owner, x.stype, x.footprint, x.health, x.build));
        let remembered =
            (self.s.ghosts.iter()).map(|g| (g.owner, g.stype, g.footprint, g.health, g.build));
        seen.chain(remembered)
            .filter(|x| self.standing_enemy(x.0))
            .map(|(_, stype, footprint, health, build)| KnownStructure {
                stype,
                at: footprint.centre(),
                health,
                complete: build >= 1.0,
            })
    }

    /// The known enemies within `radius` of a point that can hurt land
    /// units: units in vision, armed structures, and blips, each of which
    /// counts as the mean enemy land unit in vision, or the mean own one if
    /// none is.
    pub(super) fn foes(&self, at: Vec2, radius: f32) -> Force {
        let near = |p: Vec2| (p - at).length() < radius;
        let mut force = Force::default();
        let mut seen = Force::default();
        for u in &self.s.enemy_units {
            if !self.standing_enemy(u.owner) {
                continue;
            }
            if role(u.unit_type) == Role::Land {
                seen.add_unit(u.unit_type, u.health + u.shield.hp);
            }
            if near(u.pos.xy()) {
                force.add_unit(u.unit_type, u.health + u.shield.hp);
            }
        }
        for x in self.known_structures() {
            if x.complete && near(x.at) {
                force.add_structure(x.stype, x.health);
            }
        }
        let blips = self.s.blips.iter().filter(|b| near(b.pos)).count() as f32;
        if blips > 0.0 {
            let mean = if seen.units > 0.0 {
                seen
            } else {
                self.friends(self.base, f32::INFINITY)
            };
            if mean.units > 0.0 {
                force.health += blips * mean.health / mean.units;
                force.dps += blips * mean.dps / mean.units;
                force.units += blips;
            }
        }
        force
    }

    /// The player's land army within `radius` of a point.
    fn friends(&self, at: Vec2, radius: f32) -> Force {
        let mut force = Force::default();
        for u in &self.s.units {
            if role(u.info.unit_type) == Role::Land && (u.info.pos.xy() - at).length() < radius {
                force.add_unit(u.info.unit_type, u.info.health + u.info.shield.hp);
            }
        }
        force
    }

    /// Takes units out of fights they are losing: to the staging point, or
    /// from there to the rally point, where they join the next wave. Units
    /// near home, on an attack order or near an enemy commander fight on,
    /// and so do tier 4 units, which are too slow to get away.
    pub(super) fn withdraw(&mut self, stage: Vec2) {
        // A strike stays at it to the last: see `raid`.
        if self.wave == usize::MAX {
            return;
        }
        let commanders: Vec<Vec2> = (self.s.enemy_units.iter())
            .filter(|u| u.unit_type.is_commander() && self.standing_enemy(u.owner))
            .map(|u| u.pos.xy())
            .collect();
        let mut fights: BTreeMap<(u32, u32), (Vec2, Vec<UnitHandle>)> = BTreeMap::new();
        for u in self.free_units() {
            let here = u.info.pos.xy();
            let leaving = u.order == OrderInfo::Move && u.move_target.is_some();
            if role(u.info.unit_type) != Role::Land
                || !u.engaged
                || leaving
                || experimental(u.info.unit_type)
                || matches!(u.order, OrderInfo::Attack(_) | OrderInfo::AttackBlip(_))
                || (here - self.base).length() < DEFEND_RADIUS_M
                || (commanders.iter()).any(|&c| (c - here).length() < COMMANDER_PULL_M)
            {
                continue;
            }
            let cell = here / FIGHT_CELL_M;
            let fight = fights.entry((cell.y as u32, cell.x as u32)).or_default();
            fight.0 += here;
            fight.1.push(u.info.handle);
        }
        for (sum, units) in fights.into_values() {
            let at = sum / units.len() as f32;
            let own = self.friends(at, FRIENDS_M).strength();
            if self.foes(at, FOES_M).strength() <= LEAVE_AT * own {
                continue;
            }
            let behind = (stage - self.rally).length() < (at - self.rally).length();
            let target = if behind && (stage - at).length() > FALL_BACK_M {
                stage
            } else {
                self.rally
            };
            self.mark_busy(&units);
            self.push(CommandKind::Move { units, target });
        }
    }
}

#[cfg(test)]
mod tests {
    use sim::StructureTypeId as S;

    use super::super::scene::{ENEMY, HOME, Order, block, structure, unit, view};
    use super::*;

    const FIELD: Vec2 = Vec2::new(5_000.0, 1_000.0);
    const STAGE: Vec2 = Vec2::new(3_500.0, 1_000.0);

    /// Where the units at `FIELD` are told to go.
    fn leave(extra: Vec<Order>, stage: Vec2) -> Vec<(usize, Vec2)> {
        let s = view(9_000, extra);
        let mut b = Brain::new(&s).unwrap();
        b.withdraw(stage);
        (b.out.iter())
            .map(|c| match c {
                CommandKind::Move { units, target } => (units.len(), *target),
                c => panic!("{c:?}"),
            })
            .collect()
    }

    fn fight(own: usize, foes: usize) -> Vec<Order> {
        let mut all = block(0, U::LIGHT_TANK, own, FIELD);
        all.extend(block(1, U::LIGHT_TANK, foes, FIELD + Vec2::new(0.0, 90.0)));
        all
    }

    #[test]
    fn strength_grows_with_numbers_and_health() {
        let of = |n: usize, health: f32| {
            let mut f = Force::default();
            (0..n).for_each(|_| f.add_unit(U::LIGHT_TANK, health));
            f.strength()
        };
        assert!((of(8, 100.0) / of(4, 100.0) - 2.0).abs() < 1e-3);
        assert!(of(4, 50.0) < of(4, 100.0));
        let mut unarmed = Force::default();
        unarmed.add_unit(U::ENGINEER_T1, 100.0);
        unarmed.add_unit(U::MOBILE_AA, 100.0);
        assert_eq!(unarmed, Force::default());
    }

    #[test]
    fn units_leave_a_losing_fight() {
        assert_eq!(leave(fight(4, 12), STAGE), [(4, STAGE)]);
        assert!(leave(fight(8, 8), STAGE).is_empty());
        assert!(leave(fight(12, 4), STAGE).is_empty());
    }

    /// From the staging point they go on to the rally point.
    #[test]
    fn units_at_the_staging_point_fall_back_to_the_rally_point() {
        // So do units that have not reached it yet: it lies past the enemy.
        for stage in [FIELD, FIELD + Vec2::new(2_500.0, 0.0)] {
            let out = leave(fight(4, 12), stage);
            assert_eq!(out.len(), 1);
            assert!((out[0].1 - HOME).length() < 1_000.0);
        }
    }

    #[test]
    fn point_defences_count() {
        let mut all = fight(6, 1);
        assert!(leave(all.clone(), STAGE).is_empty());
        all.push(unit(0, U::AIR_SCOUT, FIELD - Vec2::new(300.0, 0.0)));
        for k in 0..6 {
            let at = FIELD + Vec2::new(60.0 * k as f32 - 100.0, 250.0);
            all.push(structure(1, S::POINT_DEFENCE_T2, at));
        }
        assert_eq!(leave(all, STAGE).len(), 1);
    }

    /// Nobody leaves the base to the enemy, or lets its commander go.
    #[test]
    fn units_stay_at_home_and_at_a_commander() {
        let at = |p: Vec2| {
            let mut all = block(0, U::LIGHT_TANK, 4, p);
            all.extend(block(1, U::LIGHT_TANK, 12, p + Vec2::new(0.0, 90.0)));
            all
        };
        assert!(leave(at(HOME + Vec2::new(700.0, 0.0)), STAGE).is_empty());
        assert!(leave(at(ENEMY - Vec2::new(150.0, 0.0)), STAGE).is_empty());
    }

    #[test]
    fn a_unit_already_leaving_is_left_alone() {
        let mut all = fight(4, 12);
        all.push(unit(0, U::SIEGE_WALKER, FIELD - Vec2::new(60.0, 0.0)));
        let mut s = view(9_000, all);
        for u in &mut s.units {
            u.engaged = u.info.unit_type != U::COMMANDER;
            if u.info.unit_type == U::LIGHT_TANK {
                u.order = OrderInfo::Move;
                u.move_target = Some(STAGE);
            }
        }
        let mut b = Brain::new(&s).unwrap();
        b.withdraw(STAGE);
        // The siege walker stays too, whatever the odds.
        assert!(b.out.is_empty(), "{:?}", b.out);
    }
}
