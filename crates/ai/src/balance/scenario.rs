//! Short set-piece fights for balance questions that whole matches
//! answer slowly: two forces set up directly on a flat map, with no
//! economy and no AI, run for a few game minutes.
//!
//! Player 0 attacks: its units attack-move to the defence point. Player 1
//! defends there, with structures as well as units; its units hold their
//! ground unless the scenario sends them forward too. Each fight reports
//! the mass each side lost, weighted by health.

use std::sync::Arc;

use sim::{Command, CommandKind, Heightmap, Sim, StructureTypeId, UnitHandle, UnitTypeId, Vec2};

use super::MINUTE;

/// The flat map's side, in samples 10 m apart: 8 km.
const SAMPLES: u32 = 801;

/// Where the defenders stand.
const DEFENCE: Vec2 = Vec2::new(6_000.0, 4_000.0);

/// One side of a fight.
#[derive(Clone, Debug, Default)]
pub struct Force {
    pub units: Vec<(UnitTypeId, u32)>,
    pub structures: Vec<(StructureTypeId, u32)>,
}

impl Force {
    /// Mass cost of the force.
    pub fn mass(&self) -> f32 {
        let u: f32 = self
            .units
            .iter()
            .map(|&(t, n)| t.def().mass * n as f32)
            .sum();
        let s: f32 = self
            .structures
            .iter()
            .map(|&(t, n)| t.def().mass * n as f32)
            .sum();
        u + s
    }
}

/// How the attackers start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Formation {
    /// A square block, as a group gathers at a staging point.
    Block,
    /// Spread evenly along a road this long, nose to the defence, as a
    /// wave strings out on a long march.
    Column { length: f32 },
}

/// Where the defending structures stand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    /// In a ring 60 m round the defence point.
    Ring,
    /// In a straight line across the attackers' way, this far apart.
    Line { spacing: f32 },
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub name: &'static str,
    /// The question the fight answers, for the report.
    pub question: &'static str,
    pub attacker: Force,
    pub formation: Formation,
    pub defender: Force,
    pub layout: Layout,
    /// Distance from the front of the attackers to the defence point.
    pub gap: f32,
    /// Send the defenders' units to meet the attackers, for a field
    /// battle.
    pub defenders_advance: bool,
    pub minutes: u32,
}

/// What a fight left. Each unit and structure counts its mass cost times
/// the share of its health left, so damage counts as well as deaths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Report {
    /// Mass cost each side started with, attacker first.
    pub mass: [f32; 2],
    /// Mass each side lost, by that measure.
    pub lost: [f32; 2],
    /// The tick the fight ended: one side had nothing left, or time ran
    /// out.
    pub tick: u32,
}

impl Report {
    /// Defender's loss per unit of the attacker's: above 1, the attacker
    /// trades well. Infinite if the attacker lost nothing.
    pub fn exchange(&self) -> f32 {
        if self.lost[0] < 1.0 {
            f32::INFINITY
        } else {
            self.lost[1] / self.lost[0]
        }
    }

    /// Share of each side's mass left standing.
    pub fn left(&self) -> [f32; 2] {
        [0, 1].map(|s| 1.0 - self.lost[s] / self.mass[s].max(1.0))
    }
}

/// Runs a fight on the caller's `rayon` pool.
pub fn run(s: &Scenario) -> Report {
    let mut sim = Sim::new(1, Arc::new(Heightmap::flat(SAMPLES, SAMPLES)));
    let mut seq = [0u32; 2];
    let mut issue = |sim: &mut Sim, player: u8, kind: CommandKind| {
        let p = usize::from(player);
        sim.insert_command(Command {
            tick: sim.current_tick(),
            player,
            seq: seq[p],
            kind,
        })
        .expect("commands for the next tick are accepted");
        seq[p] += 1;
    };
    // The attackers face +x, toward the defence point.
    let front = DEFENCE - Vec2::new(s.gap, 0.0);
    let attackers = interleave(&s.attacker.units);
    let a_spacing = spacing(&attackers);
    let at: Vec<Vec2> = match s.formation {
        Formation::Block => block(attackers.len(), a_spacing)
            .into_iter()
            .map(|o| front + o)
            .collect(),
        Formation::Column { length } => {
            let step = length / attackers.len().max(1) as f32;
            (0..attackers.len())
                .map(|k| front - Vec2::new(step * k as f32, 0.0))
                .collect()
        }
    };
    for (&t, &pos) in attackers.iter().zip(&at) {
        issue(&mut sim, 0, CommandKind::DebugSpawn { pos, unit_type: t });
    }
    // Defending structures in a ring 60 m out or a line, defending units
    // in a block in front of them, toward the attackers.
    let structures = interleave(&s.defender.structures);
    for (k, &t) in structures.iter().enumerate() {
        let pos = match s.layout {
            Layout::Ring => {
                let a = std::f32::consts::TAU * k as f32 / structures.len() as f32;
                DEFENCE + Vec2::new(libm::cosf(a), libm::sinf(a)) * 60.0
            }
            Layout::Line { spacing } => {
                let middle = (structures.len() - 1) as f32 / 2.0;
                DEFENCE + Vec2::new(0.0, (k as f32 - middle) * spacing)
            }
        };
        issue(
            &mut sim,
            1,
            CommandKind::DebugStructure {
                structure_type: t,
                pos,
            },
        );
    }
    let defenders = interleave(&s.defender.units);
    let d_spacing = spacing(&defenders);
    for (o, &t) in block(defenders.len(), d_spacing)
        .into_iter()
        .zip(&defenders)
    {
        let pos = DEFENCE - Vec2::new(120.0, 0.0) + o;
        issue(&mut sim, 1, CommandKind::DebugSpawn { pos, unit_type: t });
    }
    sim.tick_unhashed();
    let own = |sim: &Sim, p: u8| -> Vec<UnitHandle> {
        let u = sim.units();
        (0..u.len())
            .filter(|&i| u.owners()[i] == p)
            .map(|i| u.handle_at(i))
            .collect()
    };
    let units = own(&sim, 0);
    issue(
        &mut sim,
        0,
        CommandKind::AttackMove {
            units,
            target: DEFENCE,
        },
    );
    if s.defenders_advance {
        let units = own(&sim, 1);
        issue(
            &mut sim,
            1,
            CommandKind::AttackMove {
                units,
                target: front,
            },
        );
    }
    let mass = [s.attacker.mass(), s.defender.mass()];
    // Mass weighted by health left, so damage counts as well as deaths.
    let standing = |sim: &Sim| -> [f32; 2] {
        let mut m = [0.0; 2];
        let u = sim.units();
        for i in 0..u.len() {
            let d = u.types()[i].def();
            m[usize::from(u.owners()[i])] += d.mass * u.health()[i] / d.health;
        }
        let st = sim.structures();
        for j in 0..st.len() {
            let d = st.types()[j].def();
            m[usize::from(st.owners()[j])] += d.mass * st.health()[j] / d.health;
        }
        m
    };
    let end = s.minutes * MINUTE;
    while sim.current_tick() < end {
        sim.tick_unhashed();
        if sim.current_tick().is_multiple_of(10) {
            let m = standing(&sim);
            if m[0] == 0.0 || m[1] == 0.0 {
                break;
            }
        }
    }
    let left = standing(&sim);
    Report {
        mass,
        lost: [0, 1].map(|k| mass[k] - left[k]),
        tick: sim.current_tick(),
    }
}

/// The types in `counts` with their kinds spread through the order, so a
/// block or column mixes them.
fn interleave<T: Copy>(counts: &[(T, u32)]) -> Vec<T> {
    let total: u32 = counts.iter().map(|c| c.1).sum();
    let mut out = Vec::with_capacity(total as usize);
    let mut placed = vec![0u32; counts.len()];
    for k in 0..total {
        // The kind furthest behind its share of the first k + 1 places.
        let (i, _) = counts
            .iter()
            .enumerate()
            .filter(|(i, c)| placed[*i] < c.1)
            .map(|(i, c)| {
                (
                    i,
                    (k + 1) as f32 * c.1 as f32 / total as f32 - placed[i] as f32,
                )
            })
            .fold((usize::MAX, f32::MIN), |b, x| if x.1 > b.1 { x } else { b });
        placed[i] += 1;
        out.push(counts[i].0);
    }
    out
}

/// Formation spacing for these units, as group moves use it.
fn spacing(units: &[UnitTypeId]) -> f32 {
    let r = units.iter().map(|t| t.def().radius).fold(0.0f32, f32::max);
    2.0 * r + 4.0
}

/// Offsets of `n` places in a square block, its front row at x = 0 and
/// the rest behind it.
fn block(n: usize, spacing: f32) -> Vec<Vec2> {
    let side = (n as f32).sqrt().ceil().max(1.0) as usize;
    (0..n)
        .map(|k| {
            let (row, col) = (k / side, k % side);
            Vec2::new(
                -(row as f32) * spacing,
                (col as f32 - (side - 1) as f32 / 2.0) * spacing,
            )
        })
        .collect()
}

/// The standard fights, for `examples/balance.rs scenarios`.
pub fn standard() -> Vec<Scenario> {
    use StructureTypeId as S;
    use UnitTypeId as U;
    let t1 = Force {
        units: vec![(U::LIGHT_TANK, 40), (U::LIGHT_ARTILLERY, 10)],
        structures: vec![],
    };
    let t2 = Force {
        units: vec![(U::MAIN_BATTLE_TANK, 12), (U::MISSILE_LAUNCHER, 7)],
        structures: vec![],
    };
    let t3 = Force {
        units: vec![
            (U::ASSAULT_WALKER, 3),
            (U::SNIPER, 4),
            (U::HEAVY_ARTILLERY, 2),
        ],
        structures: vec![],
    };
    let wave = Force {
        units: vec![
            (U::LIGHT_TANK, 30),
            (U::LIGHT_ARTILLERY, 8),
            (U::MAIN_BATTLE_TANK, 6),
            (U::MISSILE_LAUNCHER, 4),
        ],
        structures: vec![],
    };
    let base = Force {
        units: vec![
            (U::LIGHT_TANK, 10),
            (U::LIGHT_ARTILLERY, 6),
            (U::MAIN_BATTLE_TANK, 2),
        ],
        structures: vec![(S::POINT_DEFENCE_T2, 2), (S::POINT_DEFENCE_T1, 2)],
    };
    let field = |name, question, a: &Force, d: &Force| Scenario {
        name,
        question,
        attacker: a.clone(),
        formation: Formation::Block,
        defender: d.clone(),
        layout: Layout::Ring,
        gap: 1_200.0,
        defenders_advance: true,
        minutes: 4,
    };
    let only = |t: UnitTypeId, n: u32| Force {
        units: vec![(t, n)],
        structures: vec![],
    };
    // A line of turrets held by T3 units, against one experimental or the
    // same mass of assault walkers.
    let line = |name, question, attacker: Force| Scenario {
        name,
        question,
        attacker,
        formation: Formation::Block,
        defender: Force {
            units: vec![
                (U::ASSAULT_WALKER, 8),
                (U::HEAVY_ARTILLERY, 14),
                (U::SNIPER, 6),
            ],
            structures: vec![(S::POINT_DEFENCE_T2, 26)],
        },
        layout: Layout::Line { spacing: 30.0 },
        gap: 1_000.0,
        defenders_advance: false,
        minutes: 10,
    };
    vec![
        field(
            "tanks-t2-vs-t1",
            "Direct fire only: do main battle tanks beat an equal mass of light tanks?",
            &only(U::MAIN_BATTLE_TANK, 12),
            &only(U::LIGHT_TANK, 40),
        ),
        field(
            "tanks-t3-vs-t1",
            "Direct fire only: do assault walkers beat an equal mass of light tanks?",
            &only(U::ASSAULT_WALKER, 4),
            &only(U::LIGHT_TANK, 40),
        ),
        field(
            "artillery-vs-crowd",
            "How much does an equal mass of heavy artillery kill of a block of light tanks?",
            &only(U::HEAVY_ARTILLERY, 4),
            &only(U::LIGHT_TANK, 16),
        ),
        field(
            "t2-vs-t1",
            "Does T2 beat an equal mass of T1 in the field (design: about 1.3x)?",
            &t2,
            &t1,
        ),
        field(
            "t3-vs-t1",
            "Does T3 beat an equal mass of T1 in the field (design: about 1.7x)?",
            &t3,
            &t1,
        ),
        field(
            "t3-vs-t2",
            "Does T3 beat an equal mass of T2 in the field?",
            &t3,
            &t2,
        ),
        field(
            "brood-t1-vs-bastion-t1",
            "Does a crowd of raiders and spitters hold against an equal mass of T1?",
            &Force {
                units: vec![(U::RAIDER, 80), (U::SPITTER, 30)],
                structures: vec![],
            },
            &t1,
        ),
        field(
            "brood-t3-vs-bastion-t3",
            "Do fused T3 units hold against an equal mass of built ones?",
            &Force {
                units: vec![(U::RAVAGER, 5), (U::BOMBARD, 2)],
                structures: vec![],
            },
            &t3,
        ),
        field(
            "brood-t1-vs-bastion-t3",
            "Do walkers, snipers and heavy artillery punish an equal mass of raiders?",
            &Force {
                units: vec![(U::RAIDER, 80), (U::SPITTER, 30)],
                structures: vec![],
            },
            &t3,
        ),
        Scenario {
            name: "wave-massed",
            question: "A wave arriving together against a defended base: what does it trade?",
            attacker: wave.clone(),
            formation: Formation::Block,
            defender: base.clone(),
            layout: Layout::Ring,
            gap: 1_000.0,
            defenders_advance: false,
            minutes: 5,
        },
        Scenario {
            name: "wave-strung",
            question: "The same wave strung out over 5 km, as AI waves arrive: what does it trade?",
            attacker: wave,
            formation: Formation::Column { length: 5_000.0 },
            defender: base,
            layout: Layout::Ring,
            gap: 1_000.0,
            defenders_advance: false,
            minutes: 12,
        },
        line(
            "line-siege-walker",
            "One siege walker against a fortified line: what does it trade?",
            only(U::SIEGE_WALKER, 1),
        ),
        line(
            "line-assault-walkers",
            "The same mass of assault walkers against the same line: what do they trade?",
            only(U::ASSAULT_WALKER, 33),
        ),
        field(
            "t4-vs-t3",
            "Does a siege walker beat an equal mass of assault walkers in the field?",
            &only(U::SIEGE_WALKER, 1),
            &only(U::ASSAULT_WALKER, 33),
        ),
        line(
            "line-colossus",
            "One colossus against the fortified line: what does it trade?",
            only(U::COLOSSUS, 1),
        ),
        field(
            "colossus-vs-t3",
            "Does a colossus beat an equal mass of assault walkers in the field?",
            &only(U::COLOSSUS, 1),
            &only(U::ASSAULT_WALKER, 32),
        ),
        field(
            "colossus-vs-its-parts",
            "Does a colossus beat the ravagers it is fused from?",
            &only(U::COLOSSUS, 1),
            &only(U::RAVAGER, 40),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleave_spreads_kinds() {
        let v = interleave(&[('a', 4), ('b', 2)]);
        assert_eq!(v.len(), 6);
        assert_eq!(v.iter().filter(|&&c| c == 'b').count(), 2);
        assert_ne!(v[..2], ['a', 'a'][..], "{v:?}");
    }

    #[test]
    fn standard_forces_in_field_fights_match_in_mass() {
        for s in standard().iter().filter(|s| s.defenders_advance) {
            let [a, d] = [s.attacker.mass(), s.defender.mass()];
            assert!((a / d - 1.0).abs() < 0.1, "{}: {a} against {d}", s.name);
        }
    }
}
