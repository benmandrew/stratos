//! Marching in formation on an attack-move: the block forms up, passes
//! gaps, breaks ranks for a fight, and survives changes and saves.

use std::sync::Arc;

use sim::{Command, CommandKind, Heightmap, March, SaveInfo, Sim, UnitHandle, UnitTypeId, Vec2};

struct Field {
    sim: Sim,
    seq: u32,
}

impl Field {
    /// A flat map 4 km on a side.
    fn new() -> Self {
        Self {
            sim: Sim::new(5, Arc::new(Heightmap::flat(401, 401))),
            seq: 0,
        }
    }

    fn cmd(&mut self, player: u8, kind: CommandKind) {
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

    fn tick(&mut self) {
        self.sim.tick();
        self.seq = 0;
        if let Err(e) = self.sim.check_invariants() {
            panic!("tick {}: {e}", self.sim.current_tick() - 1);
        }
    }

    /// Spawns units along a line back from `head`, artillery at its head,
    /// as units leave a factory, and returns player 0's.
    fn column(&mut self, types: &[(UnitTypeId, u32)], head: Vec2, gap: f32) -> Vec<UnitHandle> {
        let mut k = 0;
        for &(unit_type, n) in types {
            for _ in 0..n {
                let pos = head - Vec2::new(k as f32 * gap, 0.0);
                self.cmd(0, CommandKind::DebugSpawn { pos, unit_type });
                k += 1;
            }
        }
        self.tick();
        let u = self.sim.units();
        (0..u.len())
            .filter(|&i| u.owners()[i] == 0)
            .map(|i| u.handle_at(i))
            .collect()
    }

    fn attack_move(&mut self, units: Vec<UnitHandle>, target: Vec2) {
        self.cmd(0, CommandKind::AttackMove { units, target });
        self.tick();
    }

    fn march(&self) -> Option<&March> {
        self.sim
            .groups()
            .as_slice()
            .iter()
            .find_map(|g| g.march.as_ref())
    }

    /// Positions of player 0's units of one type.
    fn of(&self, t: UnitTypeId) -> Vec<Vec2> {
        let u = self.sim.units();
        (0..u.len())
            .filter(|&i| u.types()[i] == t && u.owners()[i] == 0)
            .map(|i| u.positions()[i].xy())
            .collect()
    }

    fn idle(&self) -> bool {
        self.sim.units().targets().iter().all(Option::is_none)
    }

    fn run_until(&mut self, limit: u32, done: impl Fn(&Self) -> bool) {
        for _ in 0..limit {
            if done(self) {
                return;
            }
            self.tick();
        }
        panic!("not done after {limit} ticks: {:?}", self.march());
    }
}

const TANK: UnitTypeId = UnitTypeId::LIGHT_TANK;
const GUN: UnitTypeId = UnitTypeId::LIGHT_ARTILLERY;

fn mean(v: &[Vec2]) -> Vec2 {
    v.iter().fold(Vec2::ZERO, |a, &b| a + b) / v.len() as f32
}

/// The furthest of the points from their mean.
fn spread(v: &[Vec2]) -> f32 {
    let c = mean(v);
    v.iter().map(|&p| (p - c).length()).fold(0.0, f32::max)
}

#[test]
fn a_column_forms_a_block_with_guns_behind() {
    let mut f = Field::new();
    let units = f.column(&[(GUN, 6), (TANK, 24)], Vec2::new(900.0, 2000.0), 20.0);
    f.attack_move(units, Vec2::new(3400.0, 2000.0));
    assert!(f.march().is_some());
    f.run_until(3_000, |f| f.march().is_none_or(|m| m.anchor.x > 2000.0));
    let (tanks, guns) = (f.of(TANK), f.of(GUN));
    // The column was 580 m long.
    assert!(spread(&tanks) < 100.0, "tanks spread {}", spread(&tanks));
    assert!(spread(&guns) < 100.0, "guns spread {}", spread(&guns));
    assert!(
        mean(&tanks).x > mean(&guns).x + 10.0,
        "the guns stand behind"
    );
    f.run_until(4_000, Field::idle);
    let all = [f.of(TANK), f.of(GUN)].concat();
    assert!((mean(&all) - Vec2::new(3400.0, 2000.0)).length() < 40.0);
}

#[test]
fn plain_moves_and_pairs_do_not_march() {
    let mut f = Field::new();
    let units = f.column(&[(TANK, 9)], Vec2::new(900.0, 2000.0), 20.0);
    let target = Vec2::new(3400.0, 2000.0);
    f.cmd(
        0,
        CommandKind::Move {
            units: units.clone(),
            target,
        },
    );
    f.tick();
    assert!(f.march().is_none(), "a plain move is loose");
    f.attack_move(units[..2].to_vec(), target);
    assert!(f.march().is_none(), "two units are no block");
    f.attack_move(units, target);
    assert!(f.march().is_some());
}

/// A group forms up only for a long way: on a short one it closes in at once.
#[test]
fn short_orders_close_in_at_once() {
    for (way, marches) in [(1_100.0, false), (1_300.0, true)] {
        let mut f = Field::new();
        let units = f.column(&[(TANK, 9)], Vec2::new(900.0, 2000.0), 20.0);
        let mid = mean(&f.of(TANK));
        f.attack_move(units, mid + Vec2::new(way, 0.0));
        assert_eq!(f.march().is_some(), marches, "{way} m");
    }
}

/// The front waits for the tail, but never slows by more than a fifth.
#[test]
fn a_strung_out_block_keeps_most_of_its_pace() {
    let mut f = Field::new();
    let units = f.column(&[(TANK, 30)], Vec2::new(1_000.0, 2000.0), 30.0);
    f.attack_move(units, Vec2::new(3400.0, 2000.0));
    let mut waited = false;
    for _ in 0..600 {
        let Some(m) = f.march() else { break };
        assert!(m.pace >= 0.8 - 1e-6, "pace {}", m.pace);
        waited |= m.pace < 0.99;
        f.tick();
    }
    assert!(waited);
}

/// Tanks that start behind the guns get past those that wait at their
/// places, so the block forms up and marches at full pace.
#[test]
fn the_front_gets_past_friends_that_wait() {
    let mut f = Field::new();
    for k in 0..150 {
        let pos = Vec2::new(
            1000.0 - (k / 12) as f32 * 14.0,
            1920.0 + (k % 12) as f32 * 14.0,
        );
        let unit_type = if k < 50 { GUN } else { TANK };
        f.cmd(0, CommandKind::DebugSpawn { pos, unit_type });
    }
    f.tick();
    let u = f.sim.units();
    let units = (0..u.len()).map(|i| u.handle_at(i)).collect();
    f.attack_move(units, Vec2::new(3600.0, 2000.0));
    f.run_until(2_000, |f| {
        let placed = (0..150).filter(|&i| f.sim.in_place(i)).count();
        placed >= 100 && f.march().is_some_and(|m| m.pace > 0.95)
    });
    f.run_until(6_000, Field::idle);
    let all = [f.of(TANK), f.of(GUN)].concat();
    assert!(all.iter().all(|p| p.x > 3300.0), "all got there");
}

/// Units wedged between others in the ranks do not swing to and fro.
#[test]
fn a_crowded_block_does_not_wiggle() {
    let mut f = Field::new();
    // Guns in front, so that some tanks stay stuck behind them.
    for k in 0..100 {
        let pos = Vec2::new(
            1000.0 - (k / 4) as f32 * 18.0,
            1000.0 + (k % 4) as f32 * 12.0,
        );
        let unit_type = match k {
            0..20 => GUN,
            20..80 => TANK,
            _ => UnitTypeId::MOBILE_AA,
        };
        f.cmd(0, CommandKind::DebugSpawn { pos, unit_type });
    }
    f.tick();
    let u = f.sim.units();
    let units = (0..u.len()).map(|i| u.handle_at(i)).collect();
    f.attack_move(units, Vec2::new(3700.0, 2700.0));
    for _ in 0..900 {
        f.tick();
    }
    let turn = |a: f32, b: f32| libm::remainderf(b - a, std::f32::consts::TAU);
    let mut last = f.sim.units().headings().to_vec();
    let mut turned = vec![0.0; last.len()];
    let (mut swings, mut samples) = (0, 0);
    for _ in 0..300 {
        f.tick();
        assert!(f.march().is_some());
        for (i, &h) in f.sim.units().headings().iter().enumerate() {
            let by = turn(last[i], h);
            // More than 3 degrees one way, then as much the other.
            swings += u32::from(by * turned[i] < 0.0 && by.abs().min(turned[i].abs()) > 0.05);
            samples += 1;
            (last[i], turned[i]) = (h, by);
        }
    }
    assert!(swings * 100 < samples, "{swings} swings in {samples}");
}

#[test]
fn a_block_passes_a_gap_and_forms_up_again() {
    let mut f = Field::new();
    // A wall across the map with a gap 60 m wide, in pieces, since a
    // structure is at most 320 m long.
    for k in (0..=200).filter(|k| !(99..=101).contains(k)) {
        f.cmd(
            1,
            CommandKind::DebugPlaceStructure {
                pos: Vec2::new(2000.0, k as f32 * 20.0),
                size: Vec2::new(20.0, 20.0),
            },
        );
    }
    let units = f.column(&[(TANK, 40)], Vec2::new(1200.0, 2300.0), 15.0);
    f.attack_move(units, Vec2::new(3600.0, 2000.0));
    f.run_until(6_000, |f| f.march().is_none_or(|m| m.anchor.x > 2900.0));
    let tanks = f.of(TANK);
    let near = tanks
        .iter()
        .filter(|&&p| (p - mean(&tanks)).length() < 150.0);
    let near = near.count();
    assert!(near >= 36, "{near} of 40 keep together beyond the gap");
    f.run_until(4_000, Field::idle);
    assert!(f.of(TANK).iter().all(|p| p.x > 3300.0), "all got through");
}

#[test]
fn a_block_breaks_ranks_to_fight_and_goes_on() {
    let mut f = Field::new();
    let units = f.column(&[(TANK, 30)], Vec2::new(1400.0, 2000.0), 12.0);
    for k in 0..5 {
        let pos = Vec2::new(2400.0, 1980.0 + 10.0 * k as f32);
        f.cmd(
            1,
            CommandKind::DebugSpawn {
                pos,
                unit_type: TANK,
            },
        );
    }
    f.tick();
    let target = Vec2::new(3300.0, 2000.0);
    f.attack_move(units, target);
    f.run_until(3_000, |f| f.march().is_some_and(|m| m.contact));
    f.run_until(3_000, |f| f.sim.units().owners().iter().all(|&o| o == 0));
    f.run_until(4_000, Field::idle);
    let tanks = f.of(TANK);
    assert!(tanks.len() >= 20, "{} of 30 are left", tanks.len());
    assert!((mean(&tanks) - target).length() < 60.0);
}

#[test]
fn a_march_survives_new_structures_and_a_save() {
    let mut f = Field::new();
    let units = f.column(&[(TANK, 20)], Vec2::new(900.0, 2000.0), 15.0);
    f.attack_move(units, Vec2::new(3400.0, 2000.0));
    f.run_until(3_000, |f| f.march().is_some_and(|m| m.anchor.x > 1500.0));
    // One on the anchor itself, and a wall ahead.
    let anchor = f.march().unwrap().anchor;
    for (pos, size) in [
        (anchor, Vec2::new(40.0, 40.0)),
        (Vec2::new(2400.0, 2000.0), Vec2::new(20.0, 600.0)),
    ] {
        f.cmd(1, CommandKind::DebugPlaceStructure { pos, size });
    }
    f.tick();
    f.tick();
    assert!(f.march().is_some());

    let bytes = f.sim.save(&SaveInfo::default());
    let (mut copy, _) = Sim::load(&bytes, None).unwrap();
    for _ in 0..300 {
        f.tick();
        copy.tick();
    }
    assert_eq!(copy.state_hash(), f.sim.state_hash());
    f.run_until(5_000, Field::idle);
    assert!((mean(&f.of(TANK)) - Vec2::new(3400.0, 2000.0)).length() < 40.0);
}

/// A block that marches along the edge of the map keeps the pace of one in
/// the open: no station lies off the map.
#[test]
fn a_block_marches_along_the_map_edge() {
    let ticks = |y: f32| {
        let mut f = Field::new();
        let units = f.column(&[(TANK, 40)], Vec2::new(800.0, y), 12.0);
        f.attack_move(units, Vec2::new(3_000.0, y));
        assert!(f.march().is_some());
        f.run_until(4_000, |f| f.march().is_none());
        f.sim.current_tick()
    };
    let (edge, open) = (ticks(15.0), ticks(2_000.0));
    assert!(edge as f32 <= 1.1 * open as f32, "{edge} against {open}");
}
