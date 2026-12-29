//! Bastion mechanics: the power grid.
//!
//! The grid spends energy that would otherwise be lost. In phase 7, once
//! the economy has paid for everything, what is left of a player's income
//! and does not fit in the full energy store is the *surplus*. The grid
//! sends it where the player's [`GridFocus`] says:
//!
//! - factories build up to [`FACTORY_BONUS`] faster, and use mass and
//!   energy at the higher rate;
//! - shields, generators' and personal ones alike, regenerate up to
//!   [`SHIELD_BONUS`] more;
//! - turrets and long-range guns reload up to [`GUN_BONUS`] faster, so a
//!   reload is up to a third shorter.
//!
//! A bonus is reached in the share that the surplus covers of what the
//! focus could use this tick: factories with a unit in production, damaged
//! shields that are up, and guns that are reloading. A balanced grid gives
//! each of the three a third of the surplus, whether it can use it or not.
//!
//! The stores never feed the grid, so it cannot stall the economy: the
//! energy is overflow, and the factories' extra mass must be overflow of a
//! full mass store too. After the grid has run, both stores hold exactly
//! what they would hold without it. A player with no surplus gets no
//! bonus. See `docs/factions.md` for the rules.

use crate::codec::{persist_enum, persist_struct};
use crate::economy::{MAX_PLAYERS, production_secs};
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::sim::{Sim, TICK_SECONDS};
use crate::structure_types::ShieldStats;
use crate::structures::ShieldState;
use crate::units::Combat;

/// Extra build rate of a factory at the full bonus, as a fraction of its
/// own rate.
pub const FACTORY_BONUS: f32 = 0.5;
/// Extra shield regeneration at the full bonus, as a multiple of the
/// shield's own: 3 times the regeneration in all.
pub const SHIELD_BONUS: f32 = 2.0;
/// Extra reload speed of a gun at the full bonus: 1.5 times as fast takes
/// a third off the reload.
pub const GUN_BONUS: f32 = 0.5;
/// Energy for each point of extra shield health: what a generator's
/// upkeep pays for each point of its own regeneration.
pub const SHIELD_ENERGY: f32 = 2.5;
/// Energy for each point of extra damage that a faster reload lets a gun
/// deal.
pub const GUN_ENERGY: f32 = 1.0;

/// Constants the mechanics depend on, for the balance fingerprint.
pub(crate) const BALANCE: &[f32] = &[
    FACTORY_BONUS,
    SHIELD_BONUS,
    GUN_BONUS,
    SHIELD_ENERGY,
    GUN_ENERGY,
];

/// Where a Bastion player's grid sends surplus energy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridFocus {
    /// A third each to factories, shields and guns.
    #[default]
    Balanced,
    Factories,
    Shields,
    Guns,
}
persist_enum!(GridFocus {
    0 => Balanced {},
    1 => Factories {},
    2 => Shields {},
    3 => Guns {},
});

impl GridFocus {
    /// Every focus, in the order a key steps through them.
    pub const ALL: [Self; 4] = [Self::Balanced, Self::Factories, Self::Shields, Self::Guns];

    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Factories => "factories",
            Self::Shields => "shields",
            Self::Guns => "guns",
        }
    }

    /// The next focus in [`ALL`](Self::ALL), going round.
    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    /// The fraction of the surplus for factories, shields and guns.
    fn split(self) -> [f32; 3] {
        match self {
            Self::Balanced => [1.0 / 3.0; 3],
            Self::Factories => [1.0, 0.0, 0.0],
            Self::Shields => [0.0, 1.0, 0.0],
            Self::Guns => [0.0, 0.0, 1.0],
        }
    }
}

/// One player's power grid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PowerGrid {
    pub focus: GridFocus,
    /// Energy per second that overflowed the full store in the last tick,
    /// and what the grid spent of it.
    pub surplus: f32,
    pub spent: f32,
    /// The share of the full bonus that factories, shields and guns got in
    /// the last tick, 0 to 1. Zero for those with no use for one.
    pub shares: [f32; 3],
    /// The part of a tick that the guns' reloads are ahead by, below 1.
    /// Reloads count whole ticks, so all of a player's guns skip one each
    /// time this fills.
    carry: f32,
}
persist_struct!(PowerGrid {
    focus,
    surplus,
    spent,
    shares,
    carry
});

/// The state of Bastion's mechanics.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// Per player, ticks in which the grid spent surplus energy.
    pub uses: [u64; MAX_PLAYERS],
    /// Per player; the default for players of other factions.
    pub grids: [PowerGrid; MAX_PLAYERS],
}
persist_struct!(State { uses, grids });

impl State {
    /// Player `p`'s count for reports; see [`Sim::mechanic_uses`].
    pub fn uses(&self, p: u8) -> u64 {
        self.uses.get(usize::from(p)).copied().unwrap_or(0)
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        for &n in &self.uses {
            h.write_u64(n);
        }
        for g in &self.grids {
            h.write_u8(g.focus as u8);
            h.write_f32x2(g.surplus, g.spent);
            h.write_f32x2(g.shares[0], g.shares[1]);
            h.write_f32x2(g.shares[2], g.carry);
        }
    }
}

/// Checks loaded state, once types and owners are known to be valid.
pub(crate) fn validate(sim: &Sim) -> Result<(), String> {
    let state = &sim.bastion;
    for (p, (&n, g)) in state.uses.iter().zip(&state.grids).enumerate() {
        if sim.faction(p as u8) != Faction::Bastion {
            if n > 0 {
                return Err(format!(
                    "player {p} is not Bastion, but has used it {n} times"
                ));
            }
            if *g != PowerGrid::default() {
                return Err(format!("player {p} is not Bastion, but has a power grid"));
            }
        }
        // NaN fails every range.
        let sound = g.surplus.is_finite()
            && g.surplus >= 0.0
            && (0.0..=g.surplus * 1.001 + 1e-3).contains(&g.spent)
            && g.shares.iter().all(|s| (0.0..=1.0).contains(s))
            && (0.0..1.0).contains(&g.carry);
        if !sound {
            return Err(format!("player {p} has the power grid {g:?}"));
        }
    }
    Ok(())
}

/// Phase 2, after the engineers and before targets, plans and routes, so
/// that orders given here are routed in the same tick.
pub(crate) fn unit_logic(_sim: &mut Sim) {}

/// Phase 6, after the queued events and before references to dead units
/// are dropped: the place to add or remove units and structures. Returns
/// whether it removed any.
pub(crate) fn resolve(_sim: &mut Sim) -> bool {
    false
}

/// Phase 7: changes each player's income of mass and energy, in units per
/// second, before the income multiplier applies.
pub(crate) fn income(_sim: &Sim, _mass: &mut [f32; MAX_PLAYERS], _energy: &mut [f32; MAX_PLAYERS]) {
}

/// The fewest ticks a gun of a reload of `ticks` can take between shots:
/// each tick counts at most 1 + [`GUN_BONUS`], and a carry of just under a
/// tick may be there to begin with.
pub(crate) fn fastest_reload(ticks: u16) -> u16 {
    (((f32::from(ticks) - 1.0) / (1.0 + GUN_BONUS)) as u16).max(1)
}

/// The health a shield could gain this tick at the full bonus, on top of
/// its own regeneration.
fn shield_room(sh: &ShieldState, def: &ShieldStats) -> f32 {
    if !sh.is_up() {
        return 0.0;
    }
    let own = def.regen * TICK_SECONDS;
    (SHIELD_BONUS * own).min(def.health - sh.hp - own).max(0.0)
}

/// Whether a reload tick could be skipped. A gun with one tick left fires
/// in the next tick anyway.
fn reloading(c: &Combat) -> bool {
    c.weapons.iter().any(|w| w.reload > 1)
}

impl Sim {
    /// Player `p`'s power grid, if it is Bastion.
    pub fn power_grid(&self, p: u8) -> Option<&PowerGrid> {
        let g = self.bastion.grids.get(usize::from(p))?;
        (self.faction(p) == Faction::Bastion).then_some(g)
    }

    /// The [`SetGridFocus`](crate::CommandKind::SetGridFocus) command.
    pub(crate) fn set_grid_focus(&mut self, p: u8, focus: GridFocus) {
        if self.faction(p) == Faction::Bastion
            && let Some(g) = self.bastion.grids.get_mut(usize::from(p))
        {
            g.focus = focus;
        }
    }

    /// Phase 7, once the economy's own progress is made and before
    /// finished units leave their factories and shields regenerate:
    /// spends what overflowed. `mass` and `energy` hold what this tick's
    /// income brought each player beyond its spending and its full store.
    pub(crate) fn run_power_grid(
        &mut self,
        mass: &[f32; MAX_PLAYERS],
        energy: &[f32; MAX_PLAYERS],
    ) {
        let dt = TICK_SECONDS;
        let mut on = [false; MAX_PLAYERS];
        for (p, on) in on.iter_mut().enumerate() {
            let bastion = self.factions.get(p as u8) == Faction::Bastion;
            let g = &mut self.bastion.grids[p];
            g.surplus = if bastion { energy[p] / dt } else { 0.0 };
            g.spent = 0.0;
            g.shares = [0.0; 3];
            *on = g.surplus > 0.0;
        }
        if !on.contains(&true) {
            return;
        }
        let powered = |owner: u8| on.get(usize::from(owner)) == Some(&true);

        // What each could use at the full bonus: energy for the three, and
        // mass for the factories.
        let mut want = [[0.0f32; 3]; MAX_PLAYERS];
        let mut want_mass = [0.0f32; MAX_PLAYERS];
        let mut factories: Vec<(usize, f32)> = Vec::new();
        let s = &self.structures;
        for j in 0..s.len() {
            if !powered(s.owner[j]) || !s.is_complete(j) {
                continue;
            }
            let p = usize::from(s.owner[j]);
            let t = s.stype[j].def();
            let f = &s.factory[j];
            if let Some(ut) = f.current
                && s.upgrade[j].is_none()
            {
                let u = ut.def();
                let secs = production_secs(u.build_time, u.tier, t.tier);
                let dp = (FACTORY_BONUS * dt / secs).min(1.0 - f.progress);
                if dp > 0.0 {
                    want[p][0] += dp * u.energy;
                    want_mass[p] += dp * u.mass;
                    factories.push((j, dp));
                }
            }
            if let Some(def) = &t.shield
                && self.economy.players[p].upkeep_paid
            {
                want[p][1] += SHIELD_ENERGY * shield_room(&s.shield[j], def);
            }
            if reloading(&s.combat[j]) {
                let dps: f32 = t.weapons.iter().map(|w| w.dps()).sum();
                want[p][2] += GUN_ENERGY * GUN_BONUS * dps * dt;
            }
        }
        let u = &self.units;
        for i in 0..u.len() {
            if powered(u.owner[i])
                && let Some(def) = &u.unit_type[i].def().shield
            {
                want[usize::from(u.owner[i])][1] += SHIELD_ENERGY * shield_room(&u.shield[i], def);
            }
        }

        // The share of the bonus each gets.
        let mut skip = [false; MAX_PLAYERS];
        for p in 0..MAX_PLAYERS {
            if !on[p] {
                continue;
            }
            let g = &mut self.bastion.grids[p];
            let split = g.focus.split();
            for k in 0..3 {
                if want[p][k] > 0.0 {
                    g.shares[k] = (energy[p] * split[k] / want[p][k]).min(1.0);
                }
            }
            if want_mass[p] > 0.0 {
                g.shares[0] = g.shares[0].min(mass[p] / want_mass[p]);
            }
            let spent: f32 = (0..3).map(|k| g.shares[k] * want[p][k]).sum();
            g.spent = spent / dt;
            g.carry += GUN_BONUS * g.shares[2];
            if g.carry >= 1.0 {
                g.carry -= 1.0;
                skip[p] = true;
            }
            if spent > 0.0 {
                self.bastion.uses[p] += 1;
            }
            let pe = &mut self.economy.players[p];
            pe.energy_expense += spent / dt;
            pe.mass_expense += g.shares[0] * want_mass[p] / dt;
        }

        let grids = &self.bastion.grids;
        let share =
            |owner: u8, k: usize| grids.get(usize::from(owner)).map_or(0.0, |g| g.shares[k]);
        let s = &mut self.structures;
        for (j, dp) in factories {
            let f = &mut s.factory[j];
            f.progress = (f.progress + dp * share(s.owner[j], 0)).min(1.0);
            if 1.0 - f.progress < 1e-5 {
                f.progress = 1.0;
            }
        }
        for j in 0..s.len() {
            let owner = s.owner[j];
            if !powered(owner) || !s.is_complete(j) {
                continue;
            }
            if let Some(def) = &s.stype[j].def().shield {
                let sh = &mut s.shield[j];
                sh.hp += share(owner, 1) * shield_room(sh, def);
            }
            if skip[usize::from(owner)] {
                for w in s.combat[j].weapons.iter_mut().filter(|w| w.reload > 1) {
                    w.reload -= 1;
                }
            }
        }
        let u = &mut self.units;
        for i in 0..u.len() {
            if powered(u.owner[i])
                && let Some(def) = &u.unit_type[i].def().shield
            {
                let sh = &mut u.shield[i];
                sh.hp += share(u.owner[i], 1) * shield_room(sh, def);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::commands::{Command, CommandKind};
    use crate::heightmap::Heightmap;
    use crate::map::MapInfo;
    use crate::math::Vec2;
    use crate::save::SaveInfo;
    use crate::structure_types::StructureTypeId as S;
    use crate::unit_types::UnitTypeId as U;

    /// Income multiplier that overflows both stores: 40 mass and 800
    /// energy per second.
    const RICH: f32 = 40.0;

    struct Scene {
        sim: Sim,
        seq: u32,
    }

    impl Scene {
        /// A flat 2 km map: a base with a T1 factory, a shield generator
        /// and two turrets with an enemy factory in range to shoot at.
        /// The commander's income is multiplied by `income`.
        fn new(faction: Faction, income: f32) -> Self {
            let starts = vec![Vec2::new(300.0, 300.0), Vec2::new(1_700.0, 1_700.0)];
            let info = MapInfo {
                starts: starts.clone(),
                deposits: Vec::new(),
            };
            let map = Arc::new(Heightmap::flat(201, 201));
            let mut sim = Sim::with_map(3, map, Arc::new(info));
            sim.set_faction(0, faction);
            sim.set_income_multiplier(0, income);
            let mut s = Self { sim, seq: 0 };
            for (p, pos) in starts.into_iter().enumerate() {
                let unit_type = U::COMMANDER;
                s.command(p as u8, CommandKind::DebugSpawn { pos, unit_type });
            }
            for (p, structure_type, x, y) in [
                (0, S::LAND_FACTORY_T1, 300.0, 500.0),
                (0, S::SHIELD_GENERATOR, 500.0, 300.0),
                (0, S::POINT_DEFENCE_T1, 700.0, 500.0),
                (0, S::POINT_DEFENCE_T2, 700.0, 560.0),
                (1, S::LAND_FACTORY_T3, 850.0, 530.0),
            ] {
                let pos = Vec2::new(x, y);
                let kind = CommandKind::DebugStructure {
                    structure_type,
                    pos,
                };
                s.command(p, kind);
            }
            s.tick();
            // Lattice starts with a free hub.
            let hub = usize::from(faction == Faction::Lattice);
            assert_eq!(s.sim.structures.len(), 5 + hub);
            let factories = vec![s.sim.structures.handle_at(s.row(S::LAND_FACTORY_T1))];
            s.command(
                0,
                CommandKind::QueueUnits {
                    factories,
                    unit_type: U::LIGHT_TANK,
                    count: 50,
                },
            );
            s.damage_shield();
            s
        }

        fn command(&mut self, player: u8, kind: CommandKind) {
            let tick = self.sim.current_tick();
            self.sim
                .insert_command(Command {
                    tick,
                    player,
                    seq: self.seq,
                    kind,
                })
                .unwrap();
            self.seq += 1;
        }

        fn focus(&mut self, focus: GridFocus) {
            self.command(0, CommandKind::SetGridFocus { focus });
        }

        fn tick(&mut self) {
            self.sim.tick();
            self.seq = 0;
            self.sim.check_invariants().unwrap();
            validate(&self.sim).unwrap();
        }

        fn run(&mut self, ticks: u32) {
            for _ in 0..ticks {
                self.tick();
            }
        }

        fn row(&self, t: S) -> usize {
            let s = &self.sim.structures;
            (0..s.len()).find(|&j| s.stype[j] == t).unwrap()
        }

        fn damage_shield(&mut self) {
            let j = self.row(S::SHIELD_GENERATOR);
            self.sim.structures.shield[j] = ShieldState { hp: 1.0, down: 0 };
        }

        fn shield(&self) -> f32 {
            self.sim.structures.shield[self.row(S::SHIELD_GENERATOR)].hp
        }

        fn grid(&self) -> PowerGrid {
            *self.sim.power_grid(0).unwrap()
        }

        fn stores(&self) -> (f32, f32) {
            let e = self.sim.economy().player(0).unwrap();
            (e.mass, e.energy)
        }
    }

    /// What 60 s of one focus brings: units built, shield health gained
    /// and shots fired.
    fn outcome(focus: GridFocus, income: f32) -> (u64, f32, u64) {
        let mut s = Scene::new(Faction::Bastion, income);
        s.focus(focus);
        s.run(600);
        let st = s.sim.stats();
        (st.produced, s.shield(), st.shots)
    }

    #[test]
    fn power_grid_routes_surplus_energy() {
        let factories = outcome(GridFocus::Factories, RICH);
        let shields = outcome(GridFocus::Shields, RICH);
        let guns = outcome(GridFocus::Guns, RICH);
        // Each focus raises its own output by the full bonus, and leaves
        // the other two as they are.
        assert_eq!(
            (shields.0, factories.1, factories.2),
            (guns.0, guns.1, shields.2)
        );
        let (base, best) = (shields.0 as f32, factories.0 as f32);
        assert!(base >= 4.0, "{base} units");
        assert!((best - (1.0 + FACTORY_BONUS) * base).abs() <= 1.5);
        let gain = shields.1 / guns.1;
        assert!((gain - (1.0 + SHIELD_BONUS)).abs() < 0.01, "{gain}");
        let rate = guns.2 as f32 / shields.2 as f32;
        assert!((rate - (1.0 + GUN_BONUS)).abs() < 0.05, "{rate}");
        // Balanced, this surplus feeds all three.
        let all = outcome(GridFocus::Balanced, RICH);
        assert!(all.0 > shields.0 && all.1 > guns.1 && all.2 > shields.2);
    }

    #[test]
    fn a_small_surplus_gives_part_of_the_bonus() {
        // 24 energy per second, against 10 in shield upkeep.
        let mut s = Scene::new(Faction::Bastion, 1.0);
        let (mass, energy) = ([0.0; MAX_PLAYERS], |e| {
            let mut a = [0.0; MAX_PLAYERS];
            a[0] = e * TICK_SECONDS;
            a
        });
        s.focus(GridFocus::Shields);
        s.tick();
        let full = SHIELD_ENERGY * SHIELD_BONUS * 60.0;
        s.sim.run_power_grid(&mass, &energy(0.25 * full));
        let g = s.grid();
        assert!((g.shares[1] - 0.25).abs() < 1e-3, "{g:?}");
        assert!((g.spent - 0.25 * full).abs() < 0.1 && g.spent <= g.surplus + 1e-2);
        // Balanced, shields get a third of that, and factories nothing
        // without spare mass.
        s.focus(GridFocus::Balanced);
        s.tick();
        s.sim.run_power_grid(&mass, &energy(0.25 * full));
        let g = s.grid();
        assert!((g.shares[1] - 0.25 / 3.0).abs() < 1e-3, "{g:?}");
        assert_eq!(g.shares[0], 0.0);
        // Three times what all want fills every bonus and no more.
        s.sim.run_power_grid(&[1e3; MAX_PLAYERS], &energy(1e5));
        let g = s.grid();
        assert!(g.shares.iter().all(|&x| x == 1.0 || x == 0.0) && g.shares[1] == 1.0);
        assert!(g.spent < 0.1 * g.surplus);
    }

    /// Without a surplus every focus gives the same match, tick for tick.
    #[test]
    fn no_surplus_no_bonus() {
        let run = |focus| {
            let mut s = Scene::new(Faction::Bastion, 1.0);
            s.sim.economy.players[0].energy = 0.0;
            s.focus(focus);
            for _ in 0..200 {
                s.tick();
                let g = s.grid();
                assert_eq!((g.surplus, g.spent, g.shares), (0.0, 0.0, [0.0; 3]));
            }
            assert_eq!(s.sim.mechanic_uses(0), 0);
            s.sim.bastion = State::default();
            s.sim.state_hash()
        };
        let hashes = GridFocus::ALL.map(run);
        assert!(hashes.iter().all(|&h| h == hashes[0]));
    }

    /// The grid runs on overflow alone: with it, the stores hold in every
    /// tick what they hold without it, and the economy is as efficient,
    /// from full stores through a spending spree to a stall.
    #[test]
    fn the_grid_never_stalls_the_economy() {
        let mut s = Scene::new(Faction::Bastion, RICH);
        let mut spent = 0.0;
        let mut stalled = false;
        for t in 0..900 {
            if t % 200 == 0 {
                s.focus(GridFocus::ALL[t / 200 % 4]);
                s.damage_shield();
            }
            if t == 500 {
                s.sim.set_income_multiplier(0, 0.5);
            }
            // The same tick by a faction whose grid never runs.
            let mut plain = s.sim.clone();
            plain.factions.0[0] = Faction::Lattice;
            plain.bastion.grids[0] = PowerGrid::default();
            plain.tick();
            s.tick();
            let e = *s.sim.economy().player(0).unwrap();
            let q = *plain.economy().player(0).unwrap();
            assert_eq!(s.stores(), (q.mass, q.energy), "tick {t}");
            assert_eq!((e.efficiency, e.upkeep_paid), (q.efficiency, q.upkeep_paid));
            let g = s.grid();
            if g.spent > 0.0 {
                assert!(!e.stalled() && e.energy == e.energy_capacity);
                assert!(g.shares[0] == 0.0 || e.mass == e.mass_capacity);
            }
            spent += g.spent;
            stalled |= e.stalled() || !e.upkeep_paid;
        }
        assert!(spent > 0.0 && stalled, "the match covers both");
    }

    /// Factories pay in full for what the bonus builds.
    #[test]
    fn faster_factories_use_more_mass() {
        let expense = |focus| {
            let mut s = Scene::new(Faction::Bastion, RICH);
            s.focus(focus);
            s.run(5);
            let e = s.sim.economy().player(0).unwrap();
            (e.mass_expense, e.mass_demand, s.grid())
        };
        let (plain, ..) = expense(GridFocus::Guns);
        let (fast, demand, g) = expense(GridFocus::Factories);
        assert!(plain > 0.0 && g.shares[0] == 1.0);
        assert!((fast - (1.0 + FACTORY_BONUS) * plain).abs() < 1e-2);
        // Demand stays what the economy itself asked for.
        assert!((demand - plain).abs() < 1e-2);
    }

    #[test]
    fn a_siege_walkers_shield_draws_on_the_grid() {
        let gain = |focus| {
            let mut s = Scene::new(Faction::Bastion, RICH);
            let pos = Vec2::new(300.0, 1_500.0);
            let unit_type = U::SIEGE_WALKER;
            s.command(0, CommandKind::DebugSpawn { pos, unit_type });
            s.focus(focus);
            s.tick();
            let u = &mut s.sim.units;
            let i = (0..u.len()).find(|&i| u.unit_type[i] == unit_type).unwrap();
            u.shield[i].hp = 100.0;
            s.run(50);
            s.sim.units.shield[i].hp - 100.0
        };
        assert!((gain(GridFocus::Guns) - 500.0).abs() < 1.0);
        assert!(gain(GridFocus::Shields) > 1_000.0);
    }

    #[test]
    fn only_bastion_has_a_grid() {
        let mut s = Scene::new(Faction::Lattice, RICH);
        s.focus(GridFocus::Factories);
        s.run(50);
        assert!(s.sim.power_grid(0).is_none());
        assert_eq!(s.sim.bastion.grids[0], PowerGrid::default());
        assert!(s.sim.power_grid(200).is_none());
        // The command sets the giver's grid alone.
        s.command(
            1,
            CommandKind::SetGridFocus {
                focus: GridFocus::Guns,
            },
        );
        s.tick();
        assert_eq!(s.sim.power_grid(1).unwrap().focus, GridFocus::Guns);
        assert_eq!(s.sim.power_grid(2).unwrap().focus, GridFocus::Balanced);
    }

    #[test]
    fn the_grid_survives_save_and_load() {
        let mut s = Scene::new(Faction::Bastion, RICH);
        s.focus(GridFocus::Guns);
        s.run(41);
        // A change that waits in the log is saved too.
        s.focus(GridFocus::Balanced);
        let bytes = s.sim.save(&SaveInfo::default());
        let (mut back, _) = Sim::load(&bytes, Some(&s.sim)).expect("the save loads");
        assert_eq!(back.bastion, s.sim.bastion);
        assert!(back.mechanic_uses(0) > 0 && back.power_grid(0).unwrap().shares[2] > 0.0);
        for _ in 0..200 {
            assert_eq!(back.tick(), s.sim.tick());
        }
        assert_eq!(back.power_grid(0).unwrap().focus, GridFocus::Balanced);
        // Every field is hashed.
        let base = s.sim.state_hash();
        let changes: [fn(&mut PowerGrid); 7] = [
            |g| g.focus = GridFocus::Shields,
            |g| g.surplus += 1.0,
            |g| g.spent += 1.0,
            |g| g.shares[0] += 0.5,
            |g| g.shares[1] += 0.5,
            |g| g.shares[2] += 0.5,
            |g| g.carry += 0.25,
        ];
        for change in changes {
            let mut other = s.sim.clone();
            change(&mut other.bastion.grids[0]);
            assert_ne!(other.state_hash(), base);
        }
    }

    #[test]
    fn tampered_grids_are_refused() {
        let mut s = Scene::new(Faction::Lattice, RICH);
        s.tick();
        let load = |p: usize, change: &dyn Fn(&mut PowerGrid)| {
            let mut bad = s.sim.clone();
            change(&mut bad.bastion.grids[p]);
            let bytes = bad.save(&SaveInfo::default());
            Sim::load_with(&bytes, Some(&s.sim), false).map(|_| ())
        };
        load(1, &|g| g.focus = GridFocus::Guns).expect("a sound grid loads");
        let bad: [&dyn Fn(&mut PowerGrid); 9] = [
            &|g| g.surplus = -1.0,
            &|g| g.surplus = f32::INFINITY,
            &|g| g.spent = g.surplus + 5.0,
            &|g| g.spent = f32::NAN,
            &|g| g.shares[0] = 1.5,
            &|g| g.shares[1] = f32::NAN,
            &|g| g.shares[2] = -0.5,
            &|g| g.carry = 1.0,
            &|g| g.carry = f32::NAN,
        ];
        for (k, change) in bad.into_iter().enumerate() {
            let e = load(1, change).expect_err("a bad grid is refused");
            assert!(e.to_string().contains("power grid"), "{k}: {e}");
        }
        // Player 0 is not Bastion.
        let e = load(0, &|g| g.focus = GridFocus::Guns).unwrap_err();
        assert!(e.to_string().contains("has a power grid"), "{e}");
    }

    #[test]
    fn grid_hashes_match_across_thread_counts() {
        let run = |threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            pool.unwrap().install(|| {
                let mut s = Scene::new(Faction::Bastion, RICH);
                let mut hashes = Vec::new();
                for t in 0..400 {
                    if t % 100 == 50 {
                        s.focus(GridFocus::ALL[t / 100]);
                    }
                    hashes.push(s.sim.tick());
                    s.seq = 0;
                }
                assert!(s.sim.mechanic_uses(0) > 100);
                hashes
            })
        };
        let one = run(1);
        assert_eq!(one, run(3));
        assert_eq!(one, run(8));
    }

    /// The bound on shots in flight holds for the fastest reload.
    #[test]
    fn full_guns_reload_no_faster_than_the_bound() {
        for n in 1..200u16 {
            let mut best = u16::MAX;
            for start in [0.0, 0.5, 0.99] {
                let (mut left, mut carry, mut ticks) = (n, start, 0);
                // Phase 7 of the tick that fired, then phase 4 of the next.
                while left > 0 {
                    carry += GUN_BONUS;
                    if carry >= 1.0 {
                        carry -= 1.0;
                        if left > 1 {
                            left -= 1;
                        }
                    }
                    left -= 1;
                    ticks += 1;
                }
                best = best.min(ticks);
            }
            assert!(fastest_reload(n) <= best, "{n}: {best}");
            assert!(f32::from(best) >= f32::from(n - 1) / (1.0 + GUN_BONUS));
        }
    }
}
