//! The operational layer: armies, objectives, defence, scouting and air.

use std::collections::BTreeMap;

use sim::rng::unit_f32;
use sim::{
    CommandKind, EXPERIMENTAL_TIER, Faction, Layer, OrderInfo, OwnUnitInfo, StructureKind, Target,
    UnitHandle, UnitTypeId as U, Vec2,
};

use super::assault::STAGE_RADIUS_M;
use super::economy::is_anti_air;
use super::{Brain, stream};

/// Idle combat units this close to the base walk to the rally point.
const BASE_RADIUS_M: f32 = 900.0;
/// Idle units this close to the rally point wait there for a wave.
const RALLY_RADIUS_M: f32 = 500.0;
/// Units on their way to the rally point wait for a wave this close to
/// it.
const RALLY_CROWD_M: f32 = 1_500.0;
/// Units scatter this far around the rally point.
const RALLY_SPREAD_M: f32 = 250.0;
/// Enemies this close to the base are a threat to answer.
pub(super) const DEFEND_RADIUS_M: f32 = 1_500.0;
/// Ticks between chances to launch a land wave, and between changes of
/// objective; players are staggered across the period.
pub(super) const WAVE_PERIOD: u32 = 600;
/// Ticks between air strikes.
const AIR_WAVE_PERIOD: u32 = 450;
/// Raids on the enemy commander wait for the land army: for this many land
/// units this close to the enemy start, or until the strike aircraft are
/// this many times the fewest for a raid. An army that waits at its outpost
/// counts too. With 2,100 m in place of 3,000, Lattice won 70% against
/// Bastion.
const RAID_WITH_UNITS: usize = 10;
const RAID_WITH_M: f32 = 3_000.0;
const RAID_ALONE: usize = 2;
/// No raid waits for more strike aircraft than this.
const RAID_FULL: usize = 200;
/// Bastion waits for this many against Lattice, whose commander stands
/// among anti-air posts and carriers.
const RAID_FULL_AT_LATTICE: usize = 350;
/// Chance that a waiting unit joins a wave; the rest stay as a garrison.
const WAVE_JOIN_CHANCE: f32 = 0.9;
/// Land units at least this fast, in metres per second, move in a wave's
/// fast group.
const FAST_SPEED: f32 = 8.0;
/// Waves gather spread this far round the staging point.
const STAGE_SPREAD_M: f32 = 250.0;
/// Land units this far from the base are in the field.
pub(super) const FIELD_RADIUS_M: f32 = 2_000.0;
/// Idle units in one cell of this size move as one group.
const BATCH_CELL_M: f32 = 800.0;
/// Fewer idle units than this in a cell do not go on alone. Those further
/// than this from the staging point go back to the rally point, for the
/// next wave.
const GROUP_MIN: usize = 8;
const STAGE_NEAR_M: f32 = 1_200.0;
/// From this tick on, a wave period may be an assault on the enemy base;
/// the chance rises over the ramp to its most.
const ASSAULT_FROM: u32 = 9_000;
const ASSAULT_RAMP: u32 = 18_000;
const ASSAULT_MAX_CHANCE: f32 = 0.75;
/// With this many land combat units every wave period is an assault.
const ASSAULT_ARMY: usize = 400;
/// An assault goes for known structures this close to the enemy start.
const ASSAULT_RADIUS_M: f32 = 1_500.0;
/// Units this close to a seen enemy commander go for it.
pub(super) const COMMANDER_PULL_M: f32 = 1_500.0;
/// Idle units this close to their objective search round it.
const SEARCH_RADIUS_M: f32 = 900.0;

/// What a unit is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Role {
    Land,
    Scout,
    AirScout,
    Fighter,
    Strike,
    None,
}

pub(super) fn role(t: U) -> Role {
    let d = t.def();
    if d.is_engineer() || t.is_commander() {
        return Role::None;
    }
    match t {
        U::SCOUT | U::LATTICE_OUTRIDER => Role::Scout,
        U::AIR_SCOUT | U::GNAT | U::LATTICE_SPOTTER => Role::AirScout,
        // A railway gun goes where its track goes: see `lattice`.
        _ if d.rail_bound => Role::None,
        _ if d.weapons.is_empty() => Role::None,
        _ if d.layer == Layer::Air && is_anti_air(t) => Role::Fighter,
        _ if d.layer == Layer::Air => Role::Strike,
        _ => Role::Land,
    }
}

/// Whether a type is a tier 4 unit. They walk at half the pace of the
/// slowest others, so they get groups of their own.
pub(super) fn experimental(t: U) -> bool {
    t.def().tier == EXPERIMENTAL_TIER
}

/// Whether a type moves in a wave's fast group.
pub(super) fn fast(t: U) -> bool {
    t.def().max_speed >= FAST_SPEED
}

/// Minimum units waiting at the rally point for a land wave to leave.
pub(super) fn wave_min(tick: u32) -> usize {
    (8 + tick / 600).min(40) as usize
}

/// Minimum strike aircraft for an air strike. Bastion and Lattice save up
/// for raids large enough to get through to the enemy commander and kill it.
/// Brood, which breeds few aircraft, strikes with what it has.
fn air_wave_min(faction: Faction, tick: u32) -> usize {
    let few = 3 + tick / 1_800;
    match faction {
        Faction::Brood => few.min(10) as usize,
        Faction::Bastion | Faction::Lattice => (8 * few as usize).min(RAID_FULL),
    }
}

fn idle(u: &OwnUnitInfo) -> bool {
    u.move_target.is_none() && !u.engaged
}

impl Brain<'_> {
    /// The operational layer.
    pub(super) fn army(&mut self) {
        let objective = self.objective();
        let threat = self.threat();
        let stage = self.stage(objective);
        self.go_for_commander();
        self.defend(threat);
        self.withdraw(stage);
        self.transports(stage);
        self.handle_idle(objective, stage);
        self.launch_wave(stage);
        self.launch_assault(objective, stage);
        self.air(objective, threat);
        self.scout();
    }

    fn air_rally(&self) -> Vec2 {
        let side = Vec2::new(-self.forward.y, self.forward.x);
        self.clamp(self.home_rally + side * 150.0)
    }

    /// Whether `owner` is an enemy still in the match.
    pub(super) fn standing_enemy(&self, owner: u8) -> bool {
        owner != self.me
            && self.s.match_state.player(owner).is_some_and(|p| p.in_match)
            && !self.s.match_state.is_defeated(owner)
    }

    /// Where the armies go: a seen enemy commander; else, in an assault,
    /// the enemy base; else the known enemy structure nearest the rally
    /// point. The choice holds for one wave period.
    pub(super) fn objective(&self) -> Vec2 {
        let s = self.s;
        let nearest = |from: Vec2, points: &mut dyn Iterator<Item = Vec2>| {
            points.min_by(|a, b| {
                (*a - from)
                    .length_squared()
                    .total_cmp(&(*b - from).length_squared())
                    .then(a.x.total_cmp(&b.x))
                    .then(a.y.total_cmp(&b.y))
            })
        };
        if let Some(c) = nearest(
            self.rally,
            &mut s
                .enemy_units
                .iter()
                .filter(|u| u.unit_type.is_commander() && self.standing_enemy(u.owner))
                .map(|u| u.pos.xy()),
        ) {
            return c;
        }
        let known = || {
            s.enemy_structures
                .iter()
                .filter(|x| self.standing_enemy(x.owner))
                .map(|x| x.footprint.centre())
                .chain(
                    s.ghosts
                        .iter()
                        .filter(|g| self.standing_enemy(g.owner))
                        .map(|g| g.footprint.centre()),
                )
        };
        let enemy_base = self.enemy_base;
        if self.assault() {
            // The known structure nearest the enemy start, which leads the
            // army into the base.
            return nearest(
                enemy_base,
                &mut known().filter(|&p| (p - enemy_base).length() < ASSAULT_RADIUS_M),
            )
            .unwrap_or(enemy_base);
        }
        // Known structures nearer than the enemy base, or round it.
        let from = self.rally;
        let base_d = (enemy_base - from).length();
        nearest(
            from,
            &mut known().filter(|&p| (p - from).length() < base_d + 1_500.0),
        )
        .unwrap_or(enemy_base)
    }

    /// Whether this wave period's objective is the enemy base rather than
    /// the nearest enemy structure: always once the army is large, and
    /// otherwise by chance, more often as the match goes on.
    fn assault(&self) -> bool {
        let army = self
            .s
            .units
            .iter()
            .map(|u| u.info.unit_type)
            .chain(self.s.riders.iter().map(|r| r.unit.unit_type))
            .filter(|&t| role(t) == Role::Land)
            .count();
        if army >= ASSAULT_ARMY {
            return true;
        }
        let offset = u32::from(self.me) * 37 % WAVE_PERIOD;
        let epoch = (self.tick + offset) / WAVE_PERIOD;
        let chance = self.tick.saturating_sub(ASSAULT_FROM) as f32 / ASSAULT_RAMP as f32;
        let r = sim::rng::rand_u64(
            self.s.seed,
            0,
            u64::from(epoch) ^ (u64::from(self.me) << 56),
            stream::ASSAULT,
        );
        unit_f32(r) < chance.min(ASSAULT_MAX_CHANCE)
    }

    /// The point to defend, if armed enemy land units are near the base:
    /// the one nearest the base. Aircraft are left to fighters and
    /// anti-air.
    pub(super) fn threat(&self) -> Option<Vec2> {
        let base = self.base;
        self.s
            .enemy_units
            .iter()
            .filter(|u| {
                let d = u.unit_type.def();
                !d.weapons.is_empty()
                    && d.layer == Layer::Land
                    && (u.pos.xy() - base).length() < DEFEND_RADIUS_M
            })
            .min_by(|a, b| {
                (a.pos.xy() - base)
                    .length_squared()
                    .total_cmp(&(b.pos.xy() - base).length_squared())
                    .then(a.id.cmp(&b.id))
            })
            .map(|u| u.pos.xy())
    }

    /// Land units near a seen enemy commander attack it, and so do all
    /// bombers and gunships.
    fn go_for_commander(&mut self) {
        let s = self.s;
        let Some(c) = s
            .enemy_units
            .iter()
            .find(|u| u.unit_type.is_commander() && self.standing_enemy(u.owner))
        else {
            return;
        };
        let at = c.pos.xy();
        let target = Target::Unit(c.handle);
        let units: Vec<UnitHandle> = self
            .free_units()
            .filter(|u| {
                let r = role(u.info.unit_type);
                let near = (u.info.pos.xy() - at).length() < COMMANDER_PULL_M;
                u.order != OrderInfo::Attack(target)
                    && ((r == Role::Land && near) || r == Role::Strike)
                    && !is_anti_air(u.info.unit_type)
            })
            .map(|u| u.info.handle)
            .collect();
        if !units.is_empty() {
            self.mark_busy(&units);
            for units in self.by_pace(units) {
                self.push(CommandKind::Attack { units, target });
            }
        }
    }

    /// Splits units into tier 4 units and the rest, leaving out an empty
    /// part, so that the first do not slow the second.
    fn by_pace(&self, units: Vec<UnitHandle>) -> Vec<Vec<UnitHandle>> {
        let giants: Vec<UnitHandle> = (self.s.units.iter())
            .filter(|u| experimental(u.info.unit_type))
            .map(|u| u.info.handle)
            .collect();
        let (slow, rest): (Vec<_>, Vec<_>) = units.into_iter().partition(|h| giants.contains(h));
        [rest, slow].into_iter().filter(|v| !v.is_empty()).collect()
    }

    /// Units waiting at home answer a threat to the base.
    fn defend(&mut self, threat: Option<Vec2>) {
        let Some(at) = threat else {
            return;
        };
        let base = self.base;
        let units: Vec<UnitHandle> = self
            .free_units()
            .filter(|u| {
                let here = u.info.pos.xy();
                role(u.info.unit_type) == Role::Land
                    && (self.waiting(u) || (idle(u) && (here - base).length() < BASE_RADIUS_M))
            })
            .map(|u| u.info.handle)
            .collect();
        if !units.is_empty() {
            self.mark_busy(&units);
            let target = self.clamp(at);
            for units in self.by_pace(units) {
                self.push(CommandKind::AttackMove { units, target });
            }
        }
    }

    /// Idle land units: from the base to the rally point; in the field on
    /// to the staging point, or past it to the objective, or round the
    /// objective once there. Units at the rally point wait for a wave, and
    /// units at the staging point for the assault. Units on their own do not
    /// go on: near the staging point they join the others there, and from
    /// further off they go back for the next wave. While the artillery
    /// shells the objective, units short of it wait. A tier 4 unit is slow, so
    /// it does not wait for a wave: it sets out for the staging point at
    /// once, and goes in with the assault.
    pub(super) fn handle_idle(&mut self, objective: Vec2, stage: Vec2) {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Errand {
            Rally,
            Stage,
            Push,
            Search,
        }
        let cols = (self.extent.x / BATCH_CELL_M) as u32 + 1;
        let staged = (stage - objective).length();
        let shelling = self.bombarding(objective);
        let mut in_line = Vec::new();
        let mut batches: BTreeMap<(Errand, u32, bool), Vec<UnitHandle>> = BTreeMap::new();
        for u in self.free_units() {
            if role(u.info.unit_type) != Role::Land || !idle(u) {
                continue;
            }
            let here = u.info.pos.xy();
            let to_objective = (here - objective).length();
            let giant = experimental(u.info.unit_type);
            let on_line = self.on_line(here, objective, stage);
            let errand = if shelling && on_line {
                if !self.line_goes() {
                    continue;
                }
                in_line.push(u.info.handle);
                continue;
            } else if (here - stage).length() < STAGE_RADIUS_M && !on_line {
                continue;
            } else if giant && (here - self.base).length() < BASE_RADIUS_M {
                Errand::Stage
            } else if (here - self.rally).length() < RALLY_RADIUS_M && !giant {
                continue;
            } else if (here - self.base).length() < BASE_RADIUS_M {
                Errand::Rally
            } else if to_objective < SEARCH_RADIUS_M * 0.5 {
                Errand::Search
            } else if on_line || to_objective + STAGE_RADIUS_M < staged {
                Errand::Push
            } else {
                Errand::Stage
            };
            let c = (here / BATCH_CELL_M).clamp(Vec2::ZERO, Vec2::new(1e6, 1e6));
            let cell = c.y as u32 * cols + c.x as u32;
            batches
                .entry((errand, cell, giant))
                .or_default()
                .push(u.info.handle);
        }
        // The whole line goes in together.
        for units in self.by_pace(in_line) {
            let target = self.clamp(objective + self.disc(2, stream::PUSH) * 150.0);
            self.push(CommandKind::AttackMove { units, target });
        }
        for ((errand, cell, giant), units) in batches {
            let errand = if giant || units.len() >= GROUP_MIN {
                errand
            } else {
                let middle = Vec2::new((cell % cols) as f32 + 0.5, (cell / cols) as f32 + 0.5);
                let far = (middle * BATCH_CELL_M - stage).length() > STAGE_NEAR_M;
                match errand {
                    Errand::Stage if far => Errand::Rally,
                    Errand::Push => Errand::Stage,
                    e => e,
                }
            };
            let key = (errand as u64) << 32 | u64::from(cell);
            let target = match errand {
                Errand::Rally => self.rally + self.disc(key, stream::RALLY) * RALLY_SPREAD_M,
                Errand::Stage => stage + self.disc(key, stream::PUSH) * STAGE_SPREAD_M,
                Errand::Search => objective + self.disc(key, stream::PUSH) * SEARCH_RADIUS_M,
                Errand::Push => objective + self.disc(key, stream::PUSH) * 150.0,
            };
            let target = self.clamp(target);
            self.push(match errand {
                Errand::Rally => CommandKind::Move { units, target },
                _ => CommandKind::AttackMove { units, target },
            });
        }
    }

    /// Whether a unit waits at the rally point: idle there, or on a plain
    /// move to it and within the crowd round it. Units sent to one point
    /// crowd it, and the last to come may never reach their slots: a
    /// large army queues far out, and would otherwise never leave.
    pub(super) fn waiting(&self, u: &OwnUnitInfo) -> bool {
        let near = |p: Vec2| (p - self.rally).length() < RALLY_RADIUS_M;
        let here = u.info.pos.xy();
        !u.engaged
            && match u.move_target {
                None => near(here),
                Some(t) => {
                    u.order == OrderInfo::Move
                        && near(t)
                        && (here - self.rally).length() < RALLY_CROWD_M
                }
            }
    }

    /// Whether a unit in the field is on its way back to the rally point.
    pub(super) fn going_back(&self, u: &OwnUnitInfo) -> bool {
        u.order == OrderInfo::Move
            && (u.move_target).is_some_and(|t| (t - self.rally).length() < RALLY_RADIUS_M)
    }

    /// Whether this think falls in the player's window of a period.
    pub(super) fn window(&self, period: u32) -> bool {
        let offset = u32::from(self.me) * 37 % period;
        (self.tick + offset) % period < crate::THINK_PERIOD
    }

    /// Sends most of the idle land units at the rally point to the
    /// staging point, if enough wait.
    fn launch_wave(&mut self, stage: Vec2) {
        if !self.window(WAVE_PERIOD) {
            return;
        }
        let reserve: Vec<&OwnUnitInfo> = self
            .free_units()
            .filter(|u| role(u.info.unit_type) == Role::Land && self.waiting(u))
            .collect();
        if reserve.len() < self.wave {
            return;
        }
        // One group per speed class, so that each moves at its slowest
        // member's speed and arrives together, but the slowest units do
        // not hold back the rest.
        let mut quick = Vec::new();
        let mut slow = Vec::new();
        let mut giants = Vec::new();
        for u in &reserve {
            if unit_f32(self.rand(u.info.id.0, stream::JOIN)) < WAVE_JOIN_CHANCE {
                if experimental(u.info.unit_type) {
                    giants.push(u.info.handle);
                } else if fast(u.info.unit_type) {
                    quick.push(u.info.handle);
                } else {
                    slow.push(u.info.handle);
                }
            }
        }
        let target = self.clamp(stage + self.disc(0, stream::JITTER) * STAGE_SPREAD_M);
        for units in [quick, slow, giants] {
            if !units.is_empty() {
                self.push(CommandKind::AttackMove { units, target });
            }
        }
    }

    /// Fighters guard the base and escort strikes; bombers and gunships
    /// gather, then raid the enemy commander or, as Brood, strike the enemy's
    /// economy.
    fn air(&mut self, objective: Vec2, threat: Option<Vec2>) {
        let s = self.s;
        let air_rally = self.air_rally();
        let base = self.base;
        let enemy_air = s
            .enemy_units
            .iter()
            .filter(|u| {
                u.unit_type.def().layer == Layer::Air
                    && (u.pos.xy() - base).length() < DEFEND_RADIUS_M + 500.0
            })
            .min_by(|a, b| {
                (a.pos.xy() - base)
                    .length_squared()
                    .total_cmp(&(b.pos.xy() - base).length_squared())
                    .then(a.id.cmp(&b.id))
            })
            .map(|u| u.pos.xy());
        let strike_window = self.window(AIR_WAVE_PERIOD);
        let mut fighters_home = Vec::new();
        let mut fighters_out = Vec::new();
        let mut strike_home = Vec::new();
        let mut strike_out = Vec::new();
        for u in self.free_units() {
            let r = role(u.info.unit_type);
            if !matches!(r, Role::Fighter | Role::Strike) || !idle(u) {
                continue;
            }
            let home = (u.info.pos.xy() - air_rally).length() < RALLY_RADIUS_M;
            match (r, home) {
                (Role::Fighter, true) => fighters_home.push(u.info.handle),
                (Role::Fighter, false) => fighters_out.push(u.info.handle),
                (_, true) => strike_home.push(u.info.handle),
                (_, false) => strike_out.push(u.info.handle),
            }
        }
        // Fighters answer enemy aircraft near the base.
        if let Some(at) = enemy_air {
            let units: Vec<_> = fighters_home
                .drain(..)
                .chain(fighters_out.drain(..))
                .collect();
            if !units.is_empty() {
                let target = self.clamp(at);
                self.push(CommandKind::AttackMove { units, target });
            }
        }
        if !fighters_out.is_empty() {
            let units = std::mem::take(&mut fighters_out);
            self.push(CommandKind::Move {
                units,
                target: air_rally,
            });
        }
        // Strike aircraft out in the field come back to regroup.
        if !strike_out.is_empty() {
            self.push(CommandKind::Move {
                units: strike_out,
                target: air_rally,
            });
        }
        // Gunships and bombers help at home first.
        if let Some(at) = threat
            && !strike_home.is_empty()
        {
            let target = self.clamp(at);
            self.push(CommandKind::AttackMove {
                units: std::mem::take(&mut strike_home),
                target,
            });
        }
        if strike_window && self.raid_ready(strike_home.len()) {
            // In an assault, and in every raid of a faction that saves up for
            // one, straight for the enemy commander, or where it should be:
            // on a plain move, so that the strike is not drawn off by every
            // target on the way, and goes for the commander once it sees it.
            // Otherwise at the enemy's economy.
            let raid = s.factions.get(self.me) != Faction::Brood;
            let assault = raid || self.assault();
            let target = if assault {
                self.watch_centre()
            } else {
                self.strike_target().unwrap_or(objective)
            };
            let target = self.clamp(target);
            // Half the fighters at home escort the strike.
            let escort: Vec<_> = fighters_home
                .iter()
                .copied()
                .enumerate()
                .filter(|(k, _)| k % 2 == 0)
                .map(|(_, h)| h)
                .collect();
            self.push(if assault {
                CommandKind::Move {
                    units: strike_home,
                    target,
                }
            } else {
                CommandKind::AttackMove {
                    units: strike_home,
                    target,
                }
            });
            if !escort.is_empty() {
                self.push(CommandKind::AttackMove {
                    units: escort,
                    target,
                });
            }
        }
    }

    /// Whether this many strike aircraft at home are enough to set out.
    fn raid_ready(&self, n: usize) -> bool {
        let faction = self.s.factions.get(self.me);
        let least = air_wave_min(faction, self.tick);
        if faction == Faction::Brood || self.army_attacks() {
            return n >= least;
        }
        let full = if faction == Faction::Bastion && self.against_lattice() {
            RAID_FULL_AT_LATTICE
        } else {
            RAID_FULL
        };
        n >= (RAID_ALONE * least).min(full)
    }

    /// Whether the land army is at the enemy base or at the outpost before it.
    fn army_attacks(&self) -> bool {
        let there = |u: &&OwnUnitInfo| {
            role(u.info.unit_type) == Role::Land
                && (u.info.pos.xy() - self.enemy_base).length() < RAID_WITH_M
        };
        self.s.units.iter().filter(there).count() >= RAID_WITH_UNITS
    }

    /// The known enemy economic structure nearest the base, for strikes.
    fn strike_target(&self) -> Option<Vec2> {
        let s = self.s;
        let base = self.base;
        let economic = |k: StructureKind| {
            matches!(
                k,
                StructureKind::MassExtractor | StructureKind::EnergyGenerator
            )
        };
        s.enemy_structures
            .iter()
            .filter(|x| self.standing_enemy(x.owner) && economic(x.stype.def().kind))
            .map(|x| x.footprint.centre())
            .chain(
                s.ghosts
                    .iter()
                    .filter(|g| self.standing_enemy(g.owner) && economic(g.stype.def().kind))
                    .map(|g| g.footprint.centre()),
            )
            .min_by(|a, b| {
                (*a - base)
                    .length_squared()
                    .total_cmp(&(*b - base).length_squared())
                    .then(a.x.total_cmp(&b.x))
                    .then(a.y.total_cmp(&b.y))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::{ENEMY, block, view};
    use super::*;

    /// Idle units in the field go on in groups; a few on their own go back
    /// for the next wave, or join the others if they are near.
    #[test]
    fn stragglers_go_back_and_groups_go_on() {
        let stage = Vec2::new(6_000.0, 5_000.0);
        let mark = Vec2::new(7_200.0, 5_000.0);
        let orders = |n: usize, at: Vec2| {
            let s = view(9_100, block(0, U::LIGHT_TANK, n, at));
            let mut b = Brain::new(&s).unwrap();
            b.handle_idle(mark, stage);
            let rally = b.rally;
            (b.out.iter())
                .map(|c| match c {
                    CommandKind::Move { target, .. } if (*target - rally).length() < 300.0 => {
                        "back"
                    }
                    CommandKind::AttackMove { target, .. }
                        if (*target - stage).length() < 300.0 =>
                    {
                        "stage"
                    }
                    CommandKind::AttackMove { target, .. } if (*target - mark).length() < 200.0 => {
                        "push"
                    }
                    c => panic!("{c:?}"),
                })
                .collect::<Vec<_>>()
        };
        let far = Vec2::new(3_300.0, 3_300.0);
        assert_eq!(orders(3, far), ["back"]);
        assert_eq!(orders(12, far), ["stage"]);
        assert_eq!(orders(3, stage - Vec2::new(700.0, 0.0)), ["stage"]);
        let close = mark - Vec2::new(690.0, 50.0);
        assert_eq!(orders(3, close), ["stage"]);
        assert_eq!(orders(12, close), ["push"]);
        assert!(orders(12, stage).is_empty());
    }

    /// Bombers wait until there are enough of them for a raid, and then all
    /// go at once, on a plain move to where the enemy commander should be.
    /// Fewer will do while the land army is at the enemy base.
    #[test]
    fn bombers_save_up_for_a_raid() {
        // A strike window of player 0.
        let tick = 20 * AIR_WAVE_PERIOD;
        let need = air_wave_min(Faction::Bastion, tick);
        let post = Brain::new(&view(tick, Vec::new())).unwrap().air_rally();
        let sent = |n: usize, army: usize| {
            let mut all = block(0, U::LIGHT_BOMBER, n, post - Vec2::new(90.0, 90.0));
            all.extend(block(
                0,
                U::LIGHT_TANK,
                army,
                ENEMY + Vec2::new(-2_500.0, 0.0),
            ));
            let mut s = view(tick, all);
            for u in &mut s.units {
                (u.move_target, u.engaged) = (None, false);
            }
            let mut b = Brain::new(&s).unwrap();
            b.air(Vec2::new(2_000.0, 3_000.0), None);
            let commander = b.watch_centre();
            (b.out.iter())
                .map(|c| match c {
                    CommandKind::Move { units, target } => {
                        assert_eq!(*target, commander);
                        units.len()
                    }
                    c => panic!("{c:?}"),
                })
                .sum::<usize>()
        };
        let alone = RAID_ALONE * need;
        assert_eq!(sent(alone - 1, 0), 0);
        assert_eq!(sent(alone, 0), alone);
        assert_eq!(sent(need, RAID_WITH_UNITS - 1), 0);
        assert_eq!(sent(need - 1, RAID_WITH_UNITS), 0);
        assert_eq!(sent(need, RAID_WITH_UNITS), need);
        // Late in a match a full raid is enough.
        let full = |enemy: Faction, n: usize| {
            let mut sim = sim::Sim::new(1, std::sync::Arc::new(sim::Heightmap::flat(1_001, 1_001)));
            sim.set_faction(1, enemy);
            let mut s = view(100 * AIR_WAVE_PERIOD, Vec::new());
            s.factions = *sim.view_for(0).factions();
            Brain::new(&s).unwrap().raid_ready(n)
        };
        assert!(full(Faction::Brood, RAID_FULL) && !full(Faction::Brood, RAID_FULL - 1));
        // Lattice's commander is better guarded.
        assert!(full(Faction::Lattice, RAID_FULL_AT_LATTICE));
        assert!(!full(Faction::Lattice, RAID_FULL_AT_LATTICE - 1));
        assert!(air_wave_min(Faction::Brood, tick) < need);
    }
}
