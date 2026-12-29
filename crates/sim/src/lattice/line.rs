//! Assembly lines: a factory that keeps building one type builds it
//! faster and faster.

use crate::codec::persist_struct;
use crate::faction::Faction;
use crate::hash::StateHasher;
use crate::sim::Sim;
use crate::unit_types::UnitTypeId;
use crate::units::EntityId;

/// Each unit of one type in a row adds this share to a factory's speed.
pub const LINE_STEP: f32 = 0.05;
/// The most a line multiplies a factory's speed by.
pub const LINE_MAX: f32 = 2.0;
/// A line ends once its factory has built nothing for this many ticks.
pub const LINE_IDLE_TICKS: u32 = 300;

/// A factory's run of one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Line {
    pub factory: EntityId,
    pub unit_type: UnitTypeId,
    /// Units of the type finished in a row.
    pub built: u32,
    /// Ticks since the factory last had work.
    pub idle: u32,
}
persist_struct!(Line {
    factory,
    unit_type,
    built,
    idle
});

impl Line {
    /// What the line multiplies its factory's speed by.
    pub fn rate(&self) -> f32 {
        (1.0 + LINE_STEP * self.built as f32).min(LINE_MAX)
    }

    pub fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.factory.0);
        h.write_u8(self.unit_type.0);
        h.write_u32x2(self.built, self.idle);
    }
}

fn find(lines: &[Line], factory: EntityId) -> Result<usize, usize> {
    lines.binary_search_by_key(&factory, |l| l.factory)
}

/// The run of the factory in row `j`.
pub(super) fn of(sim: &Sim, j: usize) -> Option<&Line> {
    let lines = &sim.lattice.lines;
    find(lines, sim.structures.id[j]).ok().map(|k| &lines[k])
}

/// Phase 7: how much faster the factory in row `j` builds `unit_type`
/// than one with no line.
pub(crate) fn speed(sim: &Sim, j: usize, unit_type: UnitTypeId) -> f32 {
    let lines = &sim.lattice.lines;
    match find(lines, sim.structures.id[j]) {
        Ok(k) if lines[k].unit_type == unit_type => lines[k].rate(),
        _ => 1.0,
    }
}

/// Phase 7: the factory in row `j` has finished a unit of a type.
pub(crate) fn finished(sim: &mut Sim, j: usize, unit_type: UnitTypeId) {
    if sim.faction(sim.structures.owner[j]) != Faction::Lattice {
        return;
    }
    let factory = sim.structures.id[j];
    let lines = &mut sim.lattice.lines;
    let fresh = Line {
        factory,
        unit_type,
        built: 1,
        idle: 0,
    };
    match find(lines, factory) {
        Ok(k) if lines[k].unit_type == unit_type => {
            lines[k].built = lines[k].built.saturating_add(1);
            lines[k].idle = 0;
        }
        Ok(k) => lines[k] = fresh,
        Err(k) => lines.insert(k, fresh),
    }
}

/// End of the tick: ends the lines whose factory is gone, has turned to
/// another type, or has stood idle too long.
pub(super) fn age(sim: &mut Sim) {
    if sim.lattice.lines.is_empty() {
        return;
    }
    let s = &sim.structures;
    let mut work: Vec<(EntityId, Option<UnitTypeId>)> = (0..s.len())
        .filter(|&j| s.stype[j].def().kind.is_factory())
        .map(|j| (s.id[j], s.factory[j].current))
        .collect();
    work.sort_unstable_by_key(|w| w.0);
    sim.lattice.lines.retain_mut(|l| {
        let Ok(k) = work.binary_search_by_key(&l.factory, |w| w.0) else {
            return false;
        };
        match work[k].1 {
            Some(t) => {
                l.idle = 0;
                t == l.unit_type
            }
            None => {
                l.idle += 1;
                l.idle < LINE_IDLE_TICKS
            }
        }
    });
}

pub(super) fn validate(sim: &Sim) -> Result<(), String> {
    let lines = &sim.lattice.lines;
    let s = &sim.structures;
    let sorted = lines.windows(2).all(|w| w[0].factory < w[1].factory);
    let known = |l: &Line| {
        l.built > 0
            && l.idle < LINE_IDLE_TICKS
            && (0..s.len()).any(|j| {
                s.id[j] == l.factory
                    && s.stype[j].def().kind.is_factory()
                    && sim.faction(s.owner[j]) == Faction::Lattice
                    && sim.faction(s.owner[j]).has_unit(l.unit_type)
            })
    };
    if !sorted || !lines.iter().all(known) {
        return Err("an assembly line is not valid".into());
    }
    Ok(())
}
