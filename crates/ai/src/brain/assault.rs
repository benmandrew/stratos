//! The attack from the staging point: when it goes, and in what shape.
//!
//! - It goes once most of the army in the field has gathered and is at
//!   least as strong as the enemy known round the objective, or, at longer
//!   intervals, at worse odds. A very large force goes anyway: there is no
//!   room to gather a larger one.
//! - A large force splits: a part goes round to the side with fewer known
//!   enemies, and attacks from there.
//! - With artillery and an eye on the objective, the artillery opens fire
//!   first. The rest waits out of reach of the defences and then attacks
//!   together, while the artillery goes on firing.

use sim::rng::unit_f32;
use sim::{CommandKind, Layer, OwnUnitInfo, UnitHandle, UnitTypeId as U, Vec2, WaypointKind};

use super::army::{FIELD_RADIUS_M, Role, experimental, fast, role};
use super::judge::Force;
use super::{Brain, stream};

/// Waves gather this far short of the objective, at most half way from
/// the rally point, within this radius.
const STAGE_DISTANCE_M: f32 = 1_200.0;
pub(super) const STAGE_RADIUS_M: f32 = 500.0;
/// Units at the staging point attack once they are this share of the land
/// army in the field, or at the player's window of this period.
const STAGE_SHARE: f32 = 0.6;
const STAGE_PERIOD: u32 = 1_800;
/// Known enemies this close to the objective defend it.
const DEFENCE_M: f32 = 700.0;
/// The share of the defenders' strength that a gathered force needs, and
/// that any force needs at the window.
const GO_AT: f32 = 1.1;
const RISK_AT: f32 = 0.7;
/// A force of this many goes whatever the odds.
const MASSED: usize = 150;
/// A force of this many sends this share of its units round one side,
/// through a point this far beside the objective. Known enemies this close
/// to the point count against it.
const FLANK_FROM: usize = 60;
const FLANK_SHARE: f32 = 0.28;
const FLANK_M: f32 = 900.0;
const FLANK_WATCH_M: f32 = 600.0;
/// Artillery that reaches this far outranges every point defence.
const GUN_RANGE_M: f32 = 400.0;
/// The guns that make a bombardment, in a force of at least this many.
const GUNS: usize = 4;
const GUN_FORCE: usize = 20;
/// A structure this close to the objective is worth a bombardment.
const MARK_M: f32 = 150.0;
/// The rest waits this far from the objective, beyond point defences, for
/// a window of this period. Idle units this close to that distance wait.
const LINE_M: f32 = 600.0;
const LINE_DEPTH_M: f32 = 200.0;
const LINE_PERIOD: u32 = 300;
/// Guns this close to the objective, with something to do, are at it.
const GUNS_NEAR_M: f32 = 1_300.0;
/// A scout looks from this share of its sight.
const SPOT_AT: f32 = 0.85;

/// Whether a type is mobile artillery for a bombardment.
fn gun(t: U) -> bool {
    role(t) == Role::Land
        && !experimental(t)
        && (t.def().weapons.iter())
            .any(|w| w.fires_on_radar() && w.targets.hits(Layer::Land) && w.range >= GUN_RANGE_M)
}

/// Whether there is room for a line between the staging point and the
/// objective. A target near the rally point is attacked without one.
fn has_line(objective: Vec2, stage: Vec2) -> bool {
    (stage - objective).length() >= LINE_M + STAGE_RADIUS_M
}

impl Brain<'_> {
    /// Where waves gather before they attack: short of the objective, on
    /// the side of the rally point, so that they go in together rather
    /// than one by one.
    pub(super) fn stage(&self, objective: Vec2) -> Vec2 {
        let back = self.rally - objective;
        let d = (STAGE_DISTANCE_M).min(0.5 * back.length());
        self.clamp(objective + super::normalised(back) * d)
    }

    /// Whether a unit waits at the staging point: there, and idle,
    /// fighting or on its way to a point near it. Units fighting there
    /// count: a staging point in contested ground would otherwise never
    /// fill, and the armies would grind there for the rest of the match.
    fn staged(&self, u: &OwnUnitInfo, objective: Vec2, stage: Vec2) -> bool {
        let near =
            |p: Vec2| (p - stage).length() < STAGE_RADIUS_M && !self.on_line(p, objective, stage);
        near(u.info.pos.xy()) && u.move_target.is_none_or(near)
    }

    /// Sends the units at the staging point at the objective when the time
    /// is right: see the module documentation.
    pub(super) fn launch_assault(&mut self, objective: Vec2, stage: Vec2) {
        let base = self.base;
        // Units that wait at a rally point far from home are not on their
        // way yet. Only Lattice's is ever that far.
        let far_rally = (self.rally - base).length() > FIELD_RADIUS_M;
        // Units on their way there by rail are in the field too.
        let mut out = (self.s.riders.iter())
            .filter(|r| role(r.unit.unit_type) == Role::Land)
            .filter(|r| (r.goal - stage).length() < STAGE_RADIUS_M)
            .count();
        let mut own = Force::default();
        let mut quick = Vec::new();
        let mut slow = Vec::new();
        let mut guns = Vec::new();
        let mut giants = Vec::new();
        for u in self.free_units() {
            let t = u.info.unit_type;
            if role(t) != Role::Land {
                continue;
            }
            // A staging point near home still counts its units.
            let staged = self.staged(u, objective, stage);
            if !staged && (u.info.pos.xy() - base).length() < FIELD_RADIUS_M {
                continue;
            }
            if !staged && ((far_rally && self.waiting(u)) || self.going_back(u)) {
                continue;
            }
            out += 1;
            if staged {
                own.add_unit(t, u.info.health + u.info.shield.hp);
                let part = match t {
                    _ if experimental(t) => &mut giants,
                    _ if gun(t) => &mut guns,
                    _ if fast(t) => &mut quick,
                    _ => &mut slow,
                };
                part.push(u.info.handle);
            }
        }
        let n = quick.len() + slow.len() + guns.len() + giants.len();
        if n == 0 {
            return;
        }
        let bombard = guns.len() >= GUNS
            && n >= GUN_FORCE
            && has_line(objective, stage)
            && (self.known_structures()).any(|x| (x.at - objective).length() < MARK_M);
        let spotted = bombard && self.spot(objective);

        let gathered = n >= self.wave && n as f32 >= STAGE_SHARE * out as f32;
        let window = self.window(STAGE_PERIOD);
        if !(gathered || window) {
            return;
        }
        let odds = own.strength() / self.foes(objective, DEFENCE_M).strength().max(1e-3);
        let go = n >= MASSED || (gathered && odds >= GO_AT) || (window && odds >= RISK_AT);
        if !go {
            return;
        }

        if n >= FLANK_FROM
            && let Some(side) = self.flank(objective)
        {
            let share = (FLANK_SHARE * n as f32) as usize;
            // The fastest go the long way round.
            let from = if quick.len() >= share {
                &mut quick
            } else {
                &mut slow
            };
            let units = from.split_off(from.len().saturating_sub(share));
            self.go_round(units, side, objective);
        }
        let target = self.clamp(objective + self.disc(1, stream::JITTER) * 80.0);
        let back = super::normalised(stage - objective);
        let front = if spotted {
            self.clamp(objective + back * LINE_M)
        } else {
            target
        };
        for (units, target) in [
            (guns, target),
            (quick, front),
            (slow, front),
            (giants, front),
        ] {
            if !units.is_empty() {
                self.push(CommandKind::AttackMove { units, target });
            }
        }
    }

    /// The point beside the objective to attack it through: the one with
    /// fewer known enemies of those the army can walk to.
    fn flank(&self, objective: Vec2) -> Option<Vec2> {
        let along = super::normalised(self.rally - objective);
        let across = Vec2::new(-along.y, along.x) * FLANK_M;
        // Without a difference, either will do.
        let left = unit_f32(self.rand(2, stream::JITTER)) < 0.5;
        let sides = if left {
            [objective + across, objective - across]
        } else {
            [objective - across, objective + across]
        };
        (sides.into_iter())
            .filter(|&p| self.clamp(p) == p)
            .filter_map(|p| self.s.map.landing(p, self.base))
            .map(|p| (self.foes(p, FLANK_WATCH_M).strength(), p))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }

    /// Attack-moves units to a point, and from there to the objective.
    fn go_round(&mut self, units: Vec<UnitHandle>, side: Vec2, objective: Vec2) {
        if units.is_empty() {
            return;
        }
        for (target, queue) in [(side, false), (objective, true)] {
            self.push(CommandKind::Waypoint {
                units: units.clone(),
                target,
                kind: WaypointKind::AttackMove,
                queue,
                facing: None,
            });
        }
    }

    /// Whether the player's radar or eyes reach the objective, so that
    /// artillery can fire at it. If not, the nearest land scout goes to
    /// look, and one that is there stays.
    fn spot(&mut self, objective: Vec2) -> bool {
        let to = |p: Vec2| (p - objective).length();
        let radar = (self.structures().iter())
            .filter(|x| x.info.build >= 1.0)
            .any(|x| {
                let d = x.info.stype.def();
                to(x.info.footprint.centre()) < d.vision.max(d.radar)
            });
        if radar {
            return true;
        }
        let sight = |t: U| t.def().vision.max(t.def().radar);
        let mut spotted = false;
        let mut nearest: Option<(f32, UnitHandle, Vec2)> = None;
        let mut stay = Vec::new();
        for u in self.free_units() {
            let t = u.info.unit_type;
            let here = u.info.pos.xy();
            let sees = to(here) < sight(t);
            spotted |= sees;
            if role(t) != Role::Scout {
                continue;
            }
            // From the edge of the map it may look from elsewhere.
            let look =
                self.clamp(objective + super::normalised(here - objective) * (SPOT_AT * sight(t)));
            let goes = |m: Vec2| to(m) < sight(t) || (m - look).length() < 100.0;
            if (sees && u.move_target.is_none()) || u.move_target.is_some_and(goes) {
                stay.push(u.info.handle);
            } else if nearest.is_none_or(|n| to(here) < n.0) {
                nearest = Some((to(here), u.info.handle, look));
            }
        }
        self.mark_busy(&stay);
        if stay.is_empty()
            && !spotted
            && let Some((_, h, at)) = nearest
        {
            self.mark_busy(&[h]);
            self.push(CommandKind::Move {
                units: vec![h],
                target: at,
            });
        }
        spotted
    }

    /// Whether the player's artillery is at the objective: firing near it,
    /// or on its way to do so.
    pub(super) fn bombarding(&self, objective: Vec2) -> bool {
        let at_it = |u: &&OwnUnitInfo| {
            gun(u.info.unit_type)
                && (u.engaged
                    || u.move_target
                        .is_some_and(|t| (t - objective).length() < LINE_M))
                && (u.info.pos.xy() - objective).length() < GUNS_NEAR_M
        };
        self.s.units.iter().filter(at_it).count() >= GUNS
    }

    /// Whether a place is on the line, where units wait for the artillery
    /// to do its work.
    pub(super) fn on_line(&self, p: Vec2, objective: Vec2, stage: Vec2) -> bool {
        has_line(objective, stage) && ((p - objective).length() - LINE_M).abs() < LINE_DEPTH_M
    }

    /// Whether the units on the line go in.
    pub(super) fn line_goes(&self) -> bool {
        self.window(LINE_PERIOD)
    }
}

#[cfg(test)]
mod tests {
    use sim::StructureTypeId as S;

    use super::super::scene::{ENEMY, Order, block, structure, unit, view};
    use super::*;

    /// A lone enemy structure, and where the army gathers for it.
    const MARK: Vec2 = Vec2::new(6_000.0, 5_000.0);
    const STAGE: Vec2 = Vec2::new(4_800.0, 5_000.0);
    /// A tick outside every window of player 0.
    const QUIET: u32 = 9_100;

    fn launch(tick: u32, extra: Vec<Order>) -> Vec<CommandKind> {
        let s = view(tick, extra);
        let mut b = Brain::new(&s).unwrap();
        b.launch_assault(MARK, STAGE);
        b.out
    }

    fn army(n: usize) -> Vec<Order> {
        block(0, U::LIGHT_TANK, n, STAGE - Vec2::new(80.0, 80.0))
    }

    fn defences(n: usize) -> Vec<Order> {
        // The scout shows them, from out of their reach.
        let mut all = vec![unit(0, U::AIR_SCOUT, MARK - Vec2::new(500.0, 0.0))];
        all.extend((0..n).map(|k| {
            let at = MARK + Vec2::new(0.0, 60.0 * k as f32);
            structure(1, S::POINT_DEFENCE_T2, at)
        }));
        all
    }

    /// The units sent to within `r` of a point by plain attack-moves.
    fn sent(out: &[CommandKind], at: Vec2, r: f32) -> usize {
        (out.iter())
            .filter_map(|c| match c {
                CommandKind::AttackMove { units, target } if (*target - at).length() < r => {
                    Some(units.len())
                }
                _ => None,
            })
            .sum()
    }

    #[test]
    fn a_gathered_army_goes_only_at_good_odds() {
        assert_eq!(sent(&launch(QUIET, army(30)), MARK, 100.0), 30);
        let mut all = army(30);
        all.extend(defences(8));
        assert!(launch(QUIET, all).is_empty());
    }

    #[test]
    fn a_massed_army_goes_at_any_odds() {
        let mut all = army(MASSED);
        all.extend(defences(16));
        assert!(!launch(QUIET, all).is_empty());
    }

    #[test]
    fn a_small_group_waits_for_the_rest() {
        assert!(launch(QUIET, army(3)).is_empty());
    }

    #[test]
    fn a_large_army_attacks_from_two_sides() {
        let round = |extra: Vec<Order>| {
            let out = launch(QUIET, extra);
            let legs: Vec<_> = (out.iter())
                .filter_map(|c| match c {
                    CommandKind::Waypoint {
                        units,
                        target,
                        queue,
                        ..
                    } => Some((units.len(), *target, *queue)),
                    _ => None,
                })
                .collect();
            (sent(&out, MARK, 100.0), legs)
        };
        let (front, legs) = round(army(100));
        assert_eq!((front, legs.len()), (72, 2));
        assert_eq!((legs[0].0, legs[0].2), (28, false));
        assert!((legs[0].1 - MARK).length() > 800.0);
        assert_eq!(legs[1], (28, MARK, true));

        // It goes round the side the enemy is not on.
        let side = legs[0].1;
        let mut all = army(100);
        all.extend(block(1, U::LIGHT_TANK, 4, side));
        all.push(unit(0, U::AIR_SCOUT, side));
        let (_, legs) = round(all);
        assert!((legs[0].1 - side).length() > 1_500.0, "{legs:?}");

        assert!(round(army(40)).1.is_empty());
    }

    #[test]
    fn artillery_opens_fire_before_the_rest_goes_in() {
        let mut all = army(30);
        all.extend(block(
            0,
            U::LIGHT_ARTILLERY,
            8,
            STAGE + Vec2::new(0.0, 150.0),
        ));
        all.push(structure(1, S::ENERGY_GENERATOR_T1, MARK));
        let line = MARK + super::super::normalised(STAGE - MARK) * LINE_M;
        all.push(unit(0, U::SCOUT, MARK - Vec2::new(400.0, 0.0)));
        let out = launch(QUIET, all);
        assert_eq!(sent(&out, MARK, 100.0), 8);
        assert_eq!(sent(&out, line, 100.0), 30);
    }

    /// Units on the line stay there while the artillery fires, up to the
    /// next window, and then all go in.
    #[test]
    fn the_line_goes_in_together() {
        // The rear ranks stand past 700 m.
        let line = MARK - Vec2::new(LINE_M + 150.0, 40.0);
        let sent_in = |tick: u32, guns: usize| {
            let mut all = block(0, U::LIGHT_TANK, 24, line);
            all.extend(block(
                0,
                U::LIGHT_ARTILLERY,
                guns,
                MARK - Vec2::new(420.0, 0.0),
            ));
            all.push(structure(1, S::ENERGY_GENERATOR_T1, MARK));
            all.push(unit(0, U::SCOUT, MARK - Vec2::new(430.0, 60.0)));
            let mut s = view(tick, all);
            for u in &mut s.units {
                u.engaged = u.info.unit_type == U::LIGHT_ARTILLERY;
            }
            let mut b = Brain::new(&s).unwrap();
            b.handle_idle(MARK, STAGE);
            sent(&b.out, MARK, 200.0)
        };
        assert_eq!(sent_in(QUIET, 8), 0);
        assert_eq!(sent_in(9_000, 8), 24);
        assert_eq!(sent_in(QUIET, 0), 24);
    }

    /// Units on the line, or on their way to it, are no longer at the
    /// staging point, so the next think does not send them on.
    #[test]
    fn units_sent_to_the_line_are_left_alone() {
        let mut all = army(30);
        all.extend(block(
            0,
            U::LIGHT_ARTILLERY,
            8,
            STAGE + Vec2::new(0.0, 150.0),
        ));
        all.push(structure(1, S::ENERGY_GENERATOR_T1, MARK));
        all.push(unit(0, U::SCOUT, MARK - Vec2::new(400.0, 0.0)));
        let mut s = view(QUIET, all);
        for u in &mut s.units {
            let to = match u.info.unit_type {
                U::LIGHT_TANK => MARK - Vec2::new(LINE_M + 120.0, 0.0),
                U::LIGHT_ARTILLERY => MARK,
                _ => continue,
            };
            u.move_target = Some(to);
        }
        let mut b = Brain::new(&s).unwrap();
        b.launch_assault(MARK, STAGE);
        b.handle_idle(MARK, STAGE);
        assert!(b.out.is_empty(), "{:?}", b.out);
    }

    /// With no room for a line, the whole army goes in at once.
    #[test]
    fn a_target_near_the_rally_point_gets_no_line() {
        let stage = MARK - Vec2::new(400.0, 0.0);
        let mut all = block(0, U::LIGHT_TANK, 30, stage);
        all.extend(block(
            0,
            U::LIGHT_ARTILLERY,
            8,
            stage + Vec2::new(0.0, 150.0),
        ));
        all.push(structure(1, S::ENERGY_GENERATOR_T1, MARK));
        let s = view(QUIET, all);
        let mut b = Brain::new(&s).unwrap();
        b.launch_assault(MARK, stage);
        assert_eq!(sent(&b.out, MARK, 100.0), 38);
    }

    /// A scout that sees nothing of the target goes to look at it.
    #[test]
    fn a_scout_goes_to_look() {
        let s = view(QUIET, vec![unit(0, U::SCOUT, STAGE)]);
        let mut b = Brain::new(&s).unwrap();
        assert!(!b.spot(ENEMY));
        let CommandKind::Move { units, target } = &b.out[0] else {
            panic!("{:?}", b.out);
        };
        assert!(b.is_busy(units[0]));
        let d = (*target - ENEMY).length();
        assert!(d < U::SCOUT.def().radar && d > 450.0, "{d}");
    }
}
