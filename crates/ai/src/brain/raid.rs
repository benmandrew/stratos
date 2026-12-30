//! Brood's war on Lattice and Bastion, and Lattice's on Bastion.
//!
//! - The army gathers at an *outpost* near the enemy, and most nests stand
//!   behind it (see [`super::brood`]). From home the army would walk for
//!   seven minutes, and arrive a few units at a time.
//! - From there it goes for the enemy base in one mass, a *strike*, and
//!   what is born later follows in groups while the strike lasts. Lattice's
//!   extractors reach T3 between 30 and 45 minutes, and pay it three times
//!   what Brood's whole map does, so Brood strikes it early and often. A
//!   Bastion base has turrets and shields, which only a large strike breaks.
//! - Against Lattice, small *raid* packs of the fastest land units go round the enemy army
//!   and hit what Lattice cannot guard everywhere: its extractors, the
//!   junctions that join them to a hub, and outlying hubs.
//!
//! Lattice strikes Bastion from its furthest hub in the same way, without
//! raids or fusion.
//!
//! The AI keeps no state, so a pack is known by its orders: its units have
//! an attack order on one structure, which no other land unit ever has.
//! Once the target is gone they stand idle beside its wreck. They eat it,
//! which pays Brood, and then go for the next target.

use std::collections::BTreeMap;

use sim::brood::FUSE_COUNT;
use sim::{
    CommandKind, Faction, Layer, OrderInfo, OwnUnitInfo, StructureHandle, StructureKind,
    StructureTypeId as S, Target, UnitHandle, UnitTypeId as U, Vec2,
};

use super::Brain;
use super::army::{Role, WAVE_PERIOD, role, wave_min};
use super::brood::AUTO_FUSE;
use super::economy::scheduled;
use super::scout::segment_distance;

/// Packs wanted, from this tick on.
const PACKS: usize = 2;
const RAID_TICK: u32 = 6_000;
/// The mass of a new pack: at the start of the raids, more for each
/// minute after it, and at most.
const PACK_MASS: (f32, f32, f32) = (480.0, 50.0, 1_500.0);
/// Units this close to each other, and idle, make up one pack.
const PACK_RADIUS_M: f32 = 300.0;
/// New packs come from units this close to the rally point.
const DRAFT_M: f32 = 1_200.0;
/// Idle raiders this far from the base and the rally point are out on a
/// raid.
const OUT_M: f32 = 1_000.0;
/// Room beyond the reach of a known turret.
const TURRET_MARGIN_M: f32 = 60.0;
/// Enemy units this close to a place defend it.
const GUARD_M: f32 = 500.0;
/// A pack takes on defenders of at most this share of its mass, and flees
/// from more than the second share.
const TAKE_ON: f32 = 0.4;
const FLEE: f32 = 0.9;
/// No two packs go for targets this close together.
const APART_M: f32 = 600.0;
/// Metres added to the way to a target, so that a near one of little worth
/// does not always come first.
const FAR_M: f32 = 1_500.0;
/// A pack eats the wrecks this close to it that hold at least this mass.
const FEED_M: f32 = 150.0;
const FEED_MASS: f32 = 15.0;

/// From this tick on the army gathers at the outpost, this far from the
/// enemy start.
const OUTPOST_TICK: u32 = 3_000;
const OUTPOST_M: f32 = 3_000.0;
/// Idle units this close to the outpost wait there, and so do units on
/// their way to it from this close.
const POST_RADIUS_M: f32 = 500.0;
const POST_CROWD_M: f32 = 1_000.0;
/// Brood fights at the front only against an enemy that starts this close.
/// Further away it cannot keep the front fed, and loses its nests there.
const FRONT_MAX_M: f32 = 10_000.0;
/// A rally point this far from the base is one at the front.
const FORWARD_RALLY_M: f32 = 2_000.0;
/// Idle units this close to the base or the rally point are at home.
const HOME_M: f32 = 900.0;
/// The mass that sets out on a strike, and that of the groups that follow
/// while at least `STRIKING_MASS` is at it.
const AGAINST_LATTICE: Strike = Strike {
    first: 1_250.0,
    follow: 400.0,
};
const AGAINST_BASTION: Strike = Strike {
    first: 8_000.0,
    follow: 2_500.0,
};
/// Lattice's strikes on Bastion, from this tick on.
const LATTICE_TICK: u32 = 9_000;
const LATTICE_AT_BASTION: Strike = Strike {
    first: 40_000.0,
    follow: 12_800.0,
};
const STRIKING_MASS: f32 = 1_500.0;
/// Units this close to the enemy start are at the strike.
const STRIKING_M: f32 = 2_100.0;
/// Idle units this close to it go on with the strike.
const PUSH_ON_M: f32 = 1_800.0;

struct Strike {
    first: f32,
    follow: f32,
}

/// What a raid on a structure is worth, or `None` if it is no target.
fn worth(t: S) -> Option<f32> {
    let d = t.def();
    match d.kind {
        StructureKind::MassExtractor => Some([3.0, 6.0, 12.0][usize::from(d.tier.clamp(1, 3)) - 1]),
        StructureKind::RailHub => Some(4.0),
        StructureKind::RailJunction => Some(2.0),
        _ => None,
    }
}

/// The furthest reach of a structure's guns against land units.
fn land_reach(t: S) -> f32 {
    let hits = t
        .def()
        .weapons
        .iter()
        .filter(|w| w.targets.hits(Layer::Land));
    hits.map(|w| w.range).fold(0.0, f32::max)
}

fn raider(t: U) -> bool {
    matches!(t, U::RAIDER | U::MAULER)
}

/// Units that raid together.
struct Pack {
    units: Vec<UnitHandle>,
    at: Vec2,
    mass: f32,
    target: Option<StructureHandle>,
}

impl Pack {
    fn new(target: Option<StructureHandle>) -> Self {
        Self {
            units: Vec::new(),
            at: Vec2::ZERO,
            mass: 0.0,
            target,
        }
    }

    /// Adds a unit; `at` stays the mean position.
    fn add(&mut self, u: &OwnUnitInfo) {
        let n = self.units.len() as f32;
        self.at = (self.at * n + u.info.pos.xy()) / (n + 1.0);
        self.mass += u.info.unit_type.def().mass;
        self.units.push(u.info.handle);
    }
}

/// What the player knows of the enemy, as far as raids need it.
struct Known {
    /// Targets, by structure ID: handle, place and worth.
    targets: Vec<(StructureHandle, Vec2, f32)>,
    /// Turrets: place and reach against land units, margin included.
    turrets: Vec<(Vec2, f32)>,
    /// Armed enemies in vision that can hit land units: place and mass.
    army: Vec<(Vec2, f32)>,
}

impl Known {
    /// Mass of the enemy units in vision round a place.
    fn guards(&self, p: Vec2) -> f32 {
        let near = self.army.iter().filter(|a| (a.0 - p).length() < GUARD_M);
        near.map(|a| a.1).sum()
    }
}

impl Brain<'_> {
    /// The faction of the nearest standing enemy.
    pub(super) fn enemy_faction(&self) -> Option<Faction> {
        let starts = &self.s.map.info.starts;
        (self.s.match_state.standing())
            .filter(|&p| p != self.me)
            .find(|&p| starts.get(usize::from(p)) == Some(&self.enemy_base))
            .map(|p| self.s.factions.get(p))
    }

    /// Whether the nearest standing enemy plays Lattice.
    pub(super) fn against_lattice(&self) -> bool {
        self.enemy_faction() == Some(Faction::Lattice)
    }

    /// Whether the nearest standing enemy starts too far away for Brood to
    /// keep nests and an army at the front.
    pub(super) fn far_apart(&self) -> bool {
        (self.enemy_base - self.base).length() > FRONT_MAX_M
    }

    /// The size of a strike on the nearest enemy, or `None` if the army
    /// keeps to the shared waves against it.
    fn strike_size(&self) -> Option<Strike> {
        match (self.s.factions.get(self.me), self.enemy_faction()?) {
            (Faction::Brood, _) if self.far_apart() => None,
            (Faction::Brood, Faction::Bastion) => Some(AGAINST_BASTION),
            (Faction::Brood, Faction::Lattice) => Some(AGAINST_LATTICE),
            (Faction::Lattice, Faction::Bastion) if self.tick >= LATTICE_TICK => {
                Some(LATTICE_AT_BASTION)
            }
            _ => None,
        }
    }

    fn known(&self) -> Known {
        let s = self.s;
        let mut all: Vec<_> = (s.enemy_structures.iter())
            .map(|x| (x.id, x.handle, x.owner, x.stype, x.footprint.centre()))
            .chain(
                (s.ghosts.iter())
                    .map(|g| (g.id, g.structure, g.owner, g.stype, g.footprint.centre())),
            )
            .filter(|x| self.standing_enemy(x.2))
            .collect();
        all.sort_unstable_by_key(|x| x.0);
        let army = s.enemy_units.iter().filter(|u| {
            let armed = u.unit_type.def().weapons.iter();
            armed.into_iter().any(|w| w.targets.hits(Layer::Land)) && self.standing_enemy(u.owner)
        });
        Known {
            targets: (all.iter())
                .filter(|x| s.factions.get(x.2) == Faction::Lattice)
                .filter_map(|x| Some((x.1, x.4, worth(x.3)?)))
                .collect(),
            turrets: (all.iter())
                .map(|x| (x.4, land_reach(x.3)))
                .filter(|t| t.1 > 0.0)
                .map(|t| (t.0, t.1 + TURRET_MARGIN_M))
                .collect(),
            army: army.map(|u| (u.pos.xy(), u.unit_type.def().mass)).collect(),
        }
    }

    /// The best target for a pack: worth much, near, out of reach of every
    /// known turret and of a stronger enemy, and away from the other packs'
    /// targets. A way past turrets counts against it.
    fn raid_target(
        &self,
        pack: &Pack,
        known: &Known,
        taken: &[Vec2],
    ) -> Option<(StructureHandle, Vec2)> {
        let mut best: Option<(f32, StructureHandle, Vec2)> = None;
        for &(h, at, worth) in &known.targets {
            let covered = known.turrets.iter().any(|t| (t.0 - at).length() < t.1);
            if covered
                || known.guards(at) > TAKE_ON * pack.mass
                || taken.iter().any(|&t| (t - at).length() < APART_M)
            {
                continue;
            }
            let passed = (known.turrets.iter())
                .filter(|t| segment_distance(t.0, pack.at, at) < t.1)
                .count();
            let far = (at - pack.at).length() + FAR_M;
            let score = worth / far / (1 + passed) as f32;
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, h, at));
            }
        }
        best.map(|b| (b.1, b.2))
    }

    /// Keeps packs of raiders out against Lattice.
    pub(super) fn raid(&mut self) {
        if self.tick < RAID_TICK || !self.against_lattice() {
            return;
        }
        let Some(post) = self.outpost() else {
            return;
        };
        let known = self.known();
        let (on_the_way, idle) = self.packs(post);
        let out = on_the_way.len() + idle.len();
        let mut taken: Vec<Vec2> = (on_the_way.iter())
            .filter_map(|p| known.targets.iter().find(|t| Some(t.0) == p.target))
            .map(|t| t.1)
            .collect();
        // Packs on their way go on, unless they meet more than they can take.
        let flees = |p: &Pack| known.guards(p.at) > FLEE * p.mass;
        for p in on_the_way.iter().filter(|p| !flees(p)) {
            self.mark_busy(&p.units);
        }
        let turned = on_the_way.into_iter().filter(|p| flees(p));
        for p in turned.chain(idle) {
            self.mark_busy(&p.units);
            if !flees(&p) && self.eat_wreck(&p) {
                continue;
            }
            if let Some((h, at)) = self.raid_target(&p, &known, &taken) {
                taken.push(at);
                self.attack_structure(p.units, h);
            } else {
                self.push(CommandKind::Move {
                    units: p.units,
                    target: post,
                });
            }
        }
        if out < PACKS
            && let Some(p) = self.draft(post)
            && let Some((h, _)) = self.raid_target(&p, &known, &taken)
        {
            self.mark_busy(&p.units);
            self.attack_structure(p.units, h);
        }
    }

    /// Where the army gathers for its strikes: on the straight way to the
    /// enemy start, at the last place that it can walk to. Lattice's rally
    /// point can lie further on already, and is then the outpost. `None` if
    /// there is no such place, or no strikes on this enemy.
    pub(super) fn outpost_site(&self) -> Option<Vec2> {
        self.strike_size()?;
        let mut out = (self.enemy_base - self.base).length() - OUTPOST_M;
        while out > (self.rally - self.base).length() {
            let at = self.base + self.forward * out;
            if let Some(at) = self.s.map.landing(at, self.base) {
                return Some(at);
            }
            out -= 100.0;
        }
        let forward = (self.rally - self.base).length() > FORWARD_RALLY_M;
        forward.then_some(self.rally)
    }

    fn outpost(&self) -> Option<Vec2> {
        self.outpost_site().filter(|_| self.tick >= OUTPOST_TICK)
    }

    /// Against some enemies the land army strikes in place of the shared waves.
    /// Units born at home fuse at the rally point and walk to the outpost
    /// once they are as high a tier as the nests fuse to; those born at the
    /// front fuse at the outpost. Once enough mass waits there, it goes for
    /// the enemy base together, and stays at it to the last. Units that do
    /// not fuse go to the outpost in waves.
    pub(super) fn strike(&mut self) {
        let (Some(post), Some(size)) = (self.outpost(), self.strike_size()) else {
            return;
        };
        self.wave = usize::MAX;
        let tier = scheduled(&AUTO_FUSE, self.tick);
        let calm = self.threat().is_none();
        let near = |p: Vec2| (p - post).length() < POST_RADIUS_M;
        let mut ready = Vec::new();
        let mut ready_mass = 0.0;
        let mut raw: BTreeMap<U, Vec<UnitHandle>> = BTreeMap::new();
        let mut to_post = Vec::new();
        let mut strike = Vec::new();
        let mut home = Vec::new();
        let fuse = self.s.factions.get(self.me) == Faction::Brood;
        for u in self.free_units() {
            if role(u.info.unit_type) != Role::Land || u.engaged {
                continue;
            }
            let d = u.info.unit_type.def();
            let here = u.info.pos.xy();
            let waits = match u.move_target {
                None => near(here),
                Some(t) => {
                    u.order == OrderInfo::Move && near(t) && (here - post).length() < POST_CROWD_M
                }
            };
            let fuses = d.fuses_into.is_some_and(|t| t.def().tier <= tier);
            let away = |p: Vec2| (here - p).length() > HOME_M;
            if waits && near(here) && fuses {
                raw.entry(u.info.unit_type).or_default().push(u.info.handle);
            } else if waits {
                ready.push(u.info.handle);
                ready_mass += d.mass;
            } else if u.move_target.is_some() {
                // On its way.
            } else if (here - self.enemy_base).length() < PUSH_ON_M {
                strike.push(u.info.handle);
            } else if !fuse && !(away(self.rally) && away(self.base)) {
                home.push(u.info.handle);
            } else if (away(self.rally) && away(self.base)) || (d.tier >= tier && calm) {
                to_post.push(u.info.handle);
            }
        }
        if calm && home.len() >= wave_min(self.tick) && self.window(WAVE_PERIOD) {
            to_post.extend(home);
        }
        self.mark_busy(&ready);
        self.mark_busy(&to_post);
        self.mark_busy(&strike);
        for mut units in raw.into_values() {
            self.mark_busy(&units);
            units.truncate(units.len() / FUSE_COUNT * FUSE_COUNT);
            if !units.is_empty() {
                self.push(CommandKind::Fuse { units });
            }
        }
        let enough = if self.striking() >= STRIKING_MASS {
            size.follow
        } else {
            size.first
        };
        if ready_mass >= enough {
            strike.extend(ready);
        }
        if !to_post.is_empty() {
            self.push(CommandKind::Move {
                units: to_post,
                target: post,
            });
        }
        if !strike.is_empty() {
            self.push(CommandKind::AttackMove {
                units: strike,
                target: self.clamp(self.enemy_base),
            });
        }
    }

    /// The mass of the land units at the enemy base, raiders left out.
    fn striking(&self) -> f32 {
        let own = self.s.units.iter();
        own.filter(|u| {
            role(u.info.unit_type) == Role::Land
                && !matches!(u.order, OrderInfo::Attack(Target::Structure(_)))
                && (u.info.pos.xy() - self.enemy_base).length() < STRIKING_M
        })
        .map(|u| u.info.unit_type.def().mass)
        .sum()
    }

    fn attack_structure(&mut self, units: Vec<UnitHandle>, h: StructureHandle) {
        let target = Target::Structure(h);
        self.push(CommandKind::Attack { units, target });
    }

    /// The packs that are out: those with a target, and those idle, whose
    /// target is gone.
    fn packs(&self, post: Vec2) -> (Vec<Pack>, Vec<Pack>) {
        let mut on_the_way: Vec<Pack> = Vec::new();
        let mut idle: Vec<Pack> = Vec::new();
        for u in self.free_units().filter(|u| raider(u.info.unit_type)) {
            let here = u.info.pos.xy();
            if let OrderInfo::Attack(Target::Structure(h)) = u.order
                && u.move_target.is_some()
            {
                match on_the_way.iter_mut().find(|p| p.target == Some(h)) {
                    Some(p) => p.add(u),
                    None => {
                        let mut p = Pack::new(Some(h));
                        p.add(u);
                        on_the_way.push(p);
                    }
                }
            } else if u.move_target.is_none()
                && !u.engaged
                && (here - self.base).length() > OUT_M
                && (here - self.rally).length() > OUT_M
                && (here - post).length() > OUT_M
            {
                let near = |p: &&mut Pack| (p.at - here).length() < PACK_RADIUS_M;
                match idle.iter_mut().find(near) {
                    Some(p) => p.add(u),
                    None => {
                        let mut p = Pack::new(None);
                        p.add(u);
                        idle.push(p);
                    }
                }
            }
        }
        (on_the_way, idle)
    }

    /// A new pack from the raiders that wait near the rally point or walk
    /// to it, if there are enough.
    fn draft(&self, post: Vec2) -> Option<Pack> {
        let (first, more, most) = PACK_MASS;
        let minutes = self.tick.saturating_sub(RAID_TICK) as f32 / 600.0;
        let mass = (first + more * minutes).min(most);
        let far = |u: &OwnUnitInfo| (u.info.pos.xy() - post).length();
        let mut near: Vec<&OwnUnitInfo> = self
            .free_units()
            .filter(|u| {
                raider(u.info.unit_type)
                    && !u.engaged
                    && (u.move_target.is_none() || u.order == OrderInfo::Move)
                    && far(u) < DRAFT_M
            })
            .collect();
        near.sort_by(|a, b| far(a).total_cmp(&far(b)).then(a.info.id.cmp(&b.info.id)));
        let mut pack = Pack::new(None);
        for u in near {
            if pack.mass >= mass {
                break;
            }
            pack.add(u);
        }
        (pack.mass >= mass).then_some(pack)
    }

    /// Lets an idle pack eat the wrecks beside it. Returns whether there
    /// are any.
    fn eat_wreck(&mut self, p: &Pack) -> bool {
        let nearest = (self.s.wrecks.iter())
            .filter(|w| w.mass >= FEED_MASS)
            .map(|w| w.pos.xy())
            .map(|at| ((at - p.at).length(), at))
            .filter(|w| w.0 < FEED_M)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((d, at)) = nearest else {
            return false;
        };
        // A pack that stands round the wreck eats already.
        if d > 25.0 {
            let (units, target) = (p.units.clone(), at);
            self.push(CommandKind::AttackMove { units, target });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sim::{Command, Heightmap, MapInfo, Sim};

    use super::super::brood::HOME_NESTS;
    use super::*;
    use crate::snapshot::{MapData, Snapshot};

    const HOME: Vec2 = Vec2::new(1_000.0, 1_000.0);
    const ENEMY: Vec2 = Vec2::new(9_000.0, 1_000.0);
    /// The outpost on this map.
    const POST: Vec2 = Vec2::new(6_000.0, 1_000.0);
    /// Deposits far from everything else, for enemy extractors.
    const PUMP: Vec2 = Vec2::new(6_000.0, 4_000.0);
    const NEXT_PUMP: Vec2 = Vec2::new(6_200.0, 4_000.0);

    type Order = (u8, CommandKind);

    fn unit(player: u8, unit_type: U, pos: Vec2) -> Order {
        (player, CommandKind::DebugSpawn { pos, unit_type })
    }

    fn structure(player: u8, structure_type: S, pos: Vec2) -> Order {
        let kind = CommandKind::DebugStructure {
            structure_type,
            pos,
        };
        (player, kind)
    }

    fn block(player: u8, unit_type: U, n: usize, pos: Vec2) -> Vec<Order> {
        (0..n)
            .map(|k| Vec2::new(20.0 * (k % 8) as f32, 20.0 * (k / 8) as f32))
            .map(|d| unit(player, unit_type, pos + d))
            .collect()
    }

    /// Brood's view, at `tick`, of a flat map with both commanders and
    /// `extra`, against `enemy`.
    fn view(enemy: Faction, tick: u32, extra: Vec<Order>) -> Snapshot {
        view_as(Faction::Brood, enemy, tick, extra)
    }

    fn view_as(me: Faction, enemy: Faction, tick: u32, extra: Vec<Order>) -> Snapshot {
        view_at(ENEMY, me, enemy, tick, extra)
    }

    /// The same with the enemy at `start`.
    fn view_at(start: Vec2, me: Faction, enemy: Faction, tick: u32, extra: Vec<Order>) -> Snapshot {
        let info = MapInfo {
            starts: vec![HOME, start],
            deposits: vec![PUMP, NEXT_PUMP],
        };
        // Samples are 10 m apart.
        let width = 1_001.max(start.x as u32 / 10 + 101);
        let map = Arc::new(Heightmap::flat(width, 1_001));
        let mut sim = Sim::with_map(1, map, Arc::new(info));
        sim.set_faction(0, me);
        sim.set_faction(1, enemy);
        let commanders = [unit(0, U::COMMANDER, HOME), unit(1, U::COMMANDER, start)];
        for (seq, (player, kind)) in commanders.into_iter().chain(extra).enumerate() {
            sim.insert_command(Command {
                tick: 0,
                player,
                seq: seq as u32,
                kind,
            })
            .unwrap();
        }
        for _ in 0..6 {
            sim.tick();
        }
        let view = sim.view_for(0);
        let mut s = Snapshot::capture(&view, Arc::new(MapData::from_view(&view)));
        s.tick = tick;
        s
    }

    /// The structures that packs are sent to attack.
    fn raided(b: &Brain) -> Vec<Vec2> {
        let targets = &b.known().targets;
        (b.out.iter())
            .filter_map(|c| match c {
                CommandKind::Attack {
                    target: Target::Structure(h),
                    ..
                } => targets.iter().find(|t| t.0 == *h).map(|t| t.1),
                _ => None,
            })
            .collect()
    }

    fn near(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 50.0
    }

    /// Raiders at the outpost, a pump and something to see it with.
    fn raid_scene() -> Vec<Order> {
        let mut all = block(0, U::MAULER, 16, POST);
        all.push(structure(1, S::LATTICE_MASS_EXTRACTOR_T1, PUMP));
        all.push(unit(0, U::GNAT, PUMP - Vec2::new(150.0, 0.0)));
        all
    }

    #[test]
    fn a_pack_raids_an_unguarded_extractor() {
        let s = view(Faction::Lattice, RAID_TICK, raid_scene());
        let mut b = Brain::new(&s).unwrap();
        b.raid();
        let at = raided(&b);
        assert!(at.len() == 1 && near(at[0], PUMP), "{at:?}");
        // The pack is no part of the army.
        let CommandKind::Attack { units, .. } = &b.out[0] else {
            panic!("{:?}", b.out[0]);
        };
        assert!(units.iter().all(|&h| b.is_busy(h)));

        let s = view(Faction::Lattice, RAID_TICK - 1, raid_scene());
        let mut b = Brain::new(&s).unwrap();
        b.raid();
        assert!(b.out.is_empty());
    }

    #[test]
    fn packs_leave_guarded_targets_alone() {
        let sent = |guard: Vec<Order>| {
            let mut all = raid_scene();
            all.extend(guard);
            let s = view(Faction::Lattice, RAID_TICK, all);
            let mut b = Brain::new(&s).unwrap();
            assert_eq!(b.known().targets.len(), 1);
            b.raid();
            !raided(&b).is_empty()
        };
        let by_pump = PUMP + Vec2::new(-60.0, 60.0);
        assert!(sent(Vec::new()));
        assert!(!sent(vec![structure(
            1,
            S::LATTICE_POINT_DEFENCE_T1,
            by_pump
        )]));
        assert!(!sent(block(1, U::LATTICE_HEAVY_TANK, 4, by_pump)));
    }

    /// Two packs never go for places near each other.
    #[test]
    fn packs_spread_out() {
        let mut all = raid_scene();
        all.push(structure(1, S::LATTICE_MASS_EXTRACTOR_T1, NEXT_PUMP));
        // Two packs out on a raid, their targets gone.
        all.extend(block(0, U::MAULER, 8, Vec2::new(3_000.0, 4_000.0)));
        all.extend(block(0, U::MAULER, 8, Vec2::new(3_000.0, 6_000.0)));
        let s = view(Faction::Lattice, RAID_TICK, all);
        let mut b = Brain::new(&s).unwrap();
        assert_eq!(b.known().targets.len(), 2);
        b.raid();
        assert_eq!(raided(&b).len(), 1);
        // The other one goes back to the outpost.
        assert!(b.out.iter().any(|c| matches!(
            c,
            CommandKind::Move { target, .. } if near(*target, POST)
        )));
    }

    /// How many units of a type make up a mass.
    fn enough(t: U, mass: f32) -> usize {
        (mass / t.def().mass).ceil() as usize
    }

    #[test]
    fn the_army_strikes_once_it_is_massed() {
        let strikes = |enemy: Faction, t: U, n: usize| {
            let s = view(enemy, OUTPOST_TICK, block(0, t, n, POST));
            let mut b = Brain::new(&s).unwrap();
            b.strike();
            assert_eq!(b.wave, usize::MAX);
            assert!(s.units.iter().skip(1).all(|u| b.is_busy(u.info.handle)));
            (b.out.iter()).any(|c| {
                matches!(c, CommandKind::AttackMove { target, units }
                    if near(*target, ENEMY) && units.len() == n)
            })
        };
        let n = enough(U::LOBBER, AGAINST_LATTICE.first);
        assert!(strikes(Faction::Lattice, U::LOBBER, n));
        assert!(!strikes(Faction::Lattice, U::LOBBER, n - 1));
        // A strike on Bastion takes far more.
        let n = enough(U::BOMBARD, AGAINST_BASTION.first);
        assert!(strikes(Faction::Bastion, U::BOMBARD, n));
        assert!(!strikes(Faction::Bastion, U::BOMBARD, n - 1));
    }

    /// Lattice strikes Bastion alone. Its units go to the outpost in waves.
    #[test]
    fn lattice_strikes_bastion() {
        let t = U::LATTICE_HEAVY_TANK;
        let n = enough(t, LATTICE_AT_BASTION.first);
        // A tick at which a wave may leave.
        let window = LATTICE_TICK.next_multiple_of(WAVE_PERIOD);
        let out = |enemy: Faction, tick: u32, n: usize, at: Vec2| {
            let s = view_as(Faction::Lattice, enemy, tick, block(0, t, n, at));
            let mut b = Brain::new(&s).unwrap();
            b.strike();
            let sent = |to: Vec2, attack: bool| {
                (b.out.iter()).any(|c| match c {
                    CommandKind::AttackMove { target, .. } => attack && near(*target, to),
                    CommandKind::Move { target, .. } => !attack && near(*target, to),
                    _ => false,
                })
            };
            (sent(POST, false), sent(ENEMY, true))
        };
        let bastion = Faction::Bastion;
        assert_eq!(out(bastion, LATTICE_TICK, n, POST), (false, true));
        assert_eq!(out(bastion, LATTICE_TICK, n - 1, POST), (false, false));
        assert_eq!(out(bastion, LATTICE_TICK - 1, n, POST), (false, false));
        assert_eq!(out(Faction::Brood, LATTICE_TICK, n, POST), (false, false));
        let (rally, wave) = (Vec2::new(1_600.0, 1_000.0), wave_min(window));
        assert_eq!(out(bastion, window, wave, rally), (true, false));
        assert_eq!(out(bastion, window, wave - 1, rally), (false, false));

        // They stay while the base is under attack.
        let mut all = block(0, t, wave, rally);
        all.extend(block(1, U::LIGHT_TANK, 2, HOME - Vec2::new(250.0, 0.0)));
        let s = view_as(Faction::Lattice, bastion, window, all);
        let mut b = Brain::new(&s).unwrap();
        assert!(b.threat().is_some());
        b.strike();
        assert!(b.out.is_empty(), "{:?}", b.out);
    }

    /// While the strike lasts, smaller groups follow it.
    #[test]
    fn groups_follow_a_strike() {
        let group = enough(U::LOBBER, AGAINST_LATTICE.follow);
        let follows = |n: usize| {
            let mut all = block(0, U::LOBBER, group, POST);
            all.extend(block(0, U::LOBBER, n, ENEMY - Vec2::new(1_950.0, 0.0)));
            let s = view(Faction::Lattice, OUTPOST_TICK, all);
            let mut b = Brain::new(&s).unwrap();
            b.strike();
            (b.out.iter()).any(|c| matches!(c, CommandKind::AttackMove { .. }))
        };
        assert!(follows(enough(U::LOBBER, STRIKING_MASS)));
        assert!(!follows(0));
    }

    /// Units fuse before they go to the outpost, or once there.
    #[test]
    fn units_go_to_the_outpost_fused() {
        let rally = Vec2::new(1_900.0, 1_000.0);
        let mut all = block(0, U::SPITTER, 4, rally);
        all.extend(block(0, U::LOBBER, 1, rally + Vec2::new(0.0, 100.0)));
        all.extend(block(0, U::SPITTER, 5, POST));
        let s = view(Faction::Lattice, 3_600, all);
        let mut b = Brain::new(&s).unwrap();
        b.strike();
        let sent: Vec<_> = (b.out.iter())
            .filter_map(|c| match c {
                CommandKind::Move { units, target } if near(*target, POST) => Some(units.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        let find = |t: U| s.units.iter().filter(move |u| u.info.unit_type == t);
        assert_eq!(sent, [find(U::LOBBER).next().unwrap().info.handle]);
        let fused = b.out.iter().find_map(|c| match c {
            CommandKind::Fuse { units } => Some(units),
            _ => None,
        });
        let fused = fused.unwrap();
        assert_eq!(fused.len(), FUSE_COUNT);
        assert!(
            find(U::SPITTER)
                .filter(|u| fused.contains(&u.info.handle))
                .all(|u| (u.info.pos.xy() - POST).length() < POST_RADIUS_M)
        );
    }

    /// Against another Brood the army keeps to the shared waves, and the
    /// raids are for Lattice's network alone.
    #[test]
    fn strikes_and_raids_depend_on_the_enemy() {
        let mut all = raid_scene();
        all.extend(block(0, U::LOBBER, 20, POST + Vec2::new(0.0, 200.0)));
        for enemy in [Faction::Bastion, Faction::Brood] {
            let s = view(enemy, RAID_TICK, all.clone());
            let mut b = Brain::new(&s).unwrap();
            b.raid();
            assert!(b.out.is_empty());
        }
        let s = view(Faction::Brood, RAID_TICK, all);
        let mut b = Brain::new(&s).unwrap();
        let wave = b.wave;
        b.strike();
        assert!(b.out.is_empty() && b.outpost_site().is_none());
        assert_eq!(b.wave, wave);
    }

    /// Brood keeps its army and nests at home when the enemy starts far away.
    #[test]
    fn no_front_against_a_distant_enemy() {
        let front = |x: f32, enemy| {
            let start = HOME + Vec2::new(x, 0.0);
            let s = view_at(start, Faction::Brood, enemy, OUTPOST_TICK, Vec::new());
            Brain::new(&s).unwrap().outpost_site().is_some()
        };
        for enemy in [Faction::Bastion, Faction::Lattice] {
            assert!(front(FRONT_MAX_M - 100.0, enemy));
            assert!(!front(FRONT_MAX_M + 100.0, enemy));
        }
    }

    /// The first nests stand at home and the next ones behind the outpost,
    /// where their units gather too.
    #[test]
    fn nests_go_up_behind_the_outpost() {
        let at = |x: f32| structure(0, S::NEST, Vec2::new(x, 1_000.0));
        let next_with = |mass: f32, enemy, nests: Vec<Order>, reach| {
            let mut s = view(enemy, OUTPOST_TICK, nests);
            s.economy.mass = mass;
            let b = Brain::new(&s).unwrap();
            b.nest_site(reach).map(|site| site.1)
        };
        let next = |enemy, nests, reach| next_with(0.0, enemy, nests, reach);
        let far = f32::INFINITY;
        let lattice = Faction::Lattice;
        let home = |n: usize| (0..n).map(|k| at(1_200.0 + 200.0 * k as f32)).collect();
        let last = next(lattice, home(HOME_NESTS - 1), far).unwrap();
        assert!((last - HOME).length() < 1_000.0, "{last:?}");
        let front = next(lattice, home(HOME_NESTS), far).unwrap();
        assert!((front - POST).length() < 500.0, "{front:?}");
        // The commander stays at home, and builds nests there only while
        // mass piles up.
        assert!(next(lattice, home(HOME_NESTS), 400.0).is_none());
        let spare = next_with(1_000.0, lattice, home(HOME_NESTS), 400.0).unwrap();
        assert!((spare - HOME).length() < 400.0, "{spare:?}");
        let other = next(Faction::Brood, home(HOME_NESTS), far).unwrap();
        assert!((other - HOME).length() < 1_000.0, "{other:?}");

        let mut nests: Vec<Order> = home(2);
        nests.push(at(5_800.0));
        let s = view(lattice, OUTPOST_TICK, nests);
        let mut b = Brain::new(&s).unwrap();
        b.run_nests(false);
        let rallies: Vec<_> = (b.out.iter())
            .filter_map(|c| match c {
                CommandKind::SetRally { structures, pos } => Some((structures.len(), *pos)),
                _ => None,
            })
            .collect();
        assert_eq!(rallies.len(), 2);
        assert!(rallies[0].0 == 2 && near(rallies[0].1, b.rally));
        assert!(rallies[1].0 == 1 && near(rallies[1].1, POST));
    }
}
