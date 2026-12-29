//! The operational layer: armies, objectives, defence, scouting and air.

use std::collections::BTreeMap;

use sim::rng::unit_f32;
use sim::{
    CommandKind, EXPERIMENTAL_TIER, Layer, OrderInfo, OwnUnitInfo, StructureKind, Target,
    UnitHandle, UnitTypeId as U, Vec2,
};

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
const DEFEND_RADIUS_M: f32 = 1_500.0;
/// Ticks between chances to launch a land wave, and between changes of
/// objective; players are staggered across the period.
const WAVE_PERIOD: u32 = 600;
/// Ticks between air strikes.
const AIR_WAVE_PERIOD: u32 = 450;
/// Chance that a waiting unit joins a wave; the rest stay as a garrison.
const WAVE_JOIN_CHANCE: f32 = 0.9;
/// Land units at least this fast, in metres per second, move in a wave's
/// fast group.
const FAST_SPEED: f32 = 8.0;
/// Waves gather this far short of the objective, at most half way from
/// the rally point, within this radius, spread this far.
const STAGE_DISTANCE_M: f32 = 1_200.0;
const STAGE_RADIUS_M: f32 = 500.0;
const STAGE_SPREAD_M: f32 = 250.0;
/// Units at the staging point attack once they are this share of the land
/// army in the field, or at the player's window of this period.
const STAGE_SHARE: f32 = 0.6;
const STAGE_PERIOD: u32 = 1_800;
/// Land units this far from the base are in the field.
const FIELD_RADIUS_M: f32 = 2_000.0;
/// Idle units in one cell of this size move as one group.
const BATCH_CELL_M: f32 = 800.0;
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
const COMMANDER_PULL_M: f32 = 1_500.0;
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
fn experimental(t: U) -> bool {
    t.def().tier == EXPERIMENTAL_TIER
}

/// Minimum units waiting at the rally point for a land wave to leave.
pub(super) fn wave_min(tick: u32) -> usize {
    (8 + tick / 600).min(40) as usize
}

/// Minimum strike aircraft for an air strike.
fn air_wave_min(tick: u32) -> usize {
    (3 + tick / 1_800).min(10) as usize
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

    /// Where waves gather before they attack: short of the objective, on
    /// the side of the rally point, so that they go in together rather
    /// than one by one.
    fn stage(&self, objective: Vec2) -> Vec2 {
        let back = self.rally - objective;
        let d = (STAGE_DISTANCE_M).min(0.5 * back.length());
        self.clamp(objective + super::normalised(back) * d)
    }

    /// Idle land units: from the base to the rally point; in the field on
    /// to the staging point, or past it to the objective, or round the
    /// objective once there. Units at the rally point wait for a wave, and
    /// units at the staging point for the assault. A tier 4 unit is slow, so
    /// it does not wait for a wave: it sets out for the staging point at
    /// once, and goes in with the assault.
    fn handle_idle(&mut self, objective: Vec2, stage: Vec2) {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Errand {
            Rally,
            Stage,
            Push,
            Search,
        }
        let cols = (self.extent.x / BATCH_CELL_M) as u32 + 1;
        let staged = (stage - objective).length();
        let mut batches: BTreeMap<(Errand, u32, bool), Vec<UnitHandle>> = BTreeMap::new();
        for u in self.free_units() {
            if role(u.info.unit_type) != Role::Land || !idle(u) {
                continue;
            }
            let here = u.info.pos.xy();
            let to_objective = (here - objective).length();
            let giant = experimental(u.info.unit_type);
            let errand = if (here - stage).length() < STAGE_RADIUS_M {
                continue;
            } else if giant && (here - self.base).length() < BASE_RADIUS_M {
                Errand::Stage
            } else if (here - self.rally).length() < RALLY_RADIUS_M && !giant {
                continue;
            } else if (here - self.base).length() < BASE_RADIUS_M {
                Errand::Rally
            } else if to_objective < SEARCH_RADIUS_M * 0.5 {
                Errand::Search
            } else if to_objective + STAGE_RADIUS_M < staged {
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
        for ((errand, cell, _), units) in batches {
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

    /// Whether a unit waits at the staging point: there, and idle,
    /// fighting or on its way to a point near it. Units fighting there
    /// count: a staging point in contested ground would otherwise never
    /// fill, and the armies would grind there for the rest of the match.
    fn staged(&self, u: &OwnUnitInfo, stage: Vec2) -> bool {
        let near = |p: Vec2| (p - stage).length() < STAGE_RADIUS_M;
        near(u.info.pos.xy()) && u.move_target.is_none_or(near)
    }

    /// Sends the units at the staging point at the objective once most of
    /// the army in the field has gathered there, or once the gathering has
    /// gone on long enough.
    fn launch_assault(&mut self, objective: Vec2, stage: Vec2) {
        let base = self.base;
        // Units that wait at a rally point far from home are not on their
        // way yet. Only Lattice's is ever that far.
        let far_rally = (self.rally - base).length() > FIELD_RADIUS_M;
        // Units on their way there by rail are in the field too.
        let mut out = (self.s.riders.iter())
            .filter(|r| role(r.unit.unit_type) == Role::Land)
            .filter(|r| (r.goal - stage).length() < STAGE_RADIUS_M)
            .count();
        let mut fast = Vec::new();
        let mut slow = Vec::new();
        let mut giants = Vec::new();
        for u in self.free_units() {
            if role(u.info.unit_type) != Role::Land {
                continue;
            }
            // A staging point near home still counts its units.
            let staged = self.staged(u, stage);
            if !staged && (u.info.pos.xy() - base).length() < FIELD_RADIUS_M {
                continue;
            }
            if !staged && far_rally && self.waiting(u) {
                continue;
            }
            out += 1;
            if staged {
                if experimental(u.info.unit_type) {
                    giants.push(u.info.handle);
                } else if u.info.unit_type.def().max_speed >= FAST_SPEED {
                    fast.push(u.info.handle);
                } else {
                    slow.push(u.info.handle);
                }
            }
        }
        let n = fast.len() + slow.len() + giants.len();
        let gathered = n >= self.wave && n as f32 >= STAGE_SHARE * out as f32;
        if n == 0 || !(gathered || self.window(STAGE_PERIOD)) {
            return;
        }
        let target = self.clamp(objective + self.disc(1, stream::JITTER) * 80.0);
        for units in [fast, slow, giants] {
            if !units.is_empty() {
                self.push(CommandKind::AttackMove { units, target });
            }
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
        let mut fast = Vec::new();
        let mut slow = Vec::new();
        let mut giants = Vec::new();
        for u in &reserve {
            if unit_f32(self.rand(u.info.id.0, stream::JOIN)) < WAVE_JOIN_CHANCE {
                if experimental(u.info.unit_type) {
                    giants.push(u.info.handle);
                } else if u.info.unit_type.def().max_speed >= FAST_SPEED {
                    fast.push(u.info.handle);
                } else {
                    slow.push(u.info.handle);
                }
            }
        }
        let target = self.clamp(stage + self.disc(0, stream::JITTER) * STAGE_SPREAD_M);
        for units in [fast, slow, giants] {
            if !units.is_empty() {
                self.push(CommandKind::AttackMove { units, target });
            }
        }
    }

    /// Fighters guard the base and escort strikes; bombers and gunships
    /// gather, then strike the enemy's economy.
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
        if strike_window && strike_home.len() >= air_wave_min(self.tick) {
            // In an assault, straight for the enemy commander, or where it
            // should be: on a plain move, so that the strike is not drawn
            // off by every target on the way, and goes for the commander
            // once it sees it. Otherwise at the enemy's economy.
            let assault = self.assault();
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
