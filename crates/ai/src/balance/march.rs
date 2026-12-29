//! Measures how armies move: which units are stuck and why, and how many
//! march alone. `examples/balance.rs` prints the totals of a sweep.

use sim::nav::cell_flags;
use sim::units::NO_GROUP;
use sim::{EntityId, Layer, Order, Sim, TICK_SECONDS, Vec2};

/// Ticks between samples.
pub const PERIOD: u32 = 50;
/// A unit with somewhere to go is stuck if it covered less than this share
/// of the ground its group's pace allows since the last sample.
const STUCK_SHARE: f32 = 0.3;
/// Navigation cells round a stuck unit searched for its cause.
const NEAR_CELLS: i32 = 3;
/// A marching unit is alone with fewer than [`COMPANY`] friends within
/// [`COMPANY_M`].
const COMPANY_M: f32 = 150.0;
const COMPANY: usize = 5;
/// Units this close to where their order ends are not on a march.
const MARCH_M: f32 = 400.0;
/// An idle unit this far from every friendly structure, with hardly a
/// friend near, is stranded: it gave up its order on the way.
const STRANDED_M: f32 = 600.0;

/// Totals over samples of armed land units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marches {
    /// Units with somewhere to go that are not holding to fight.
    pub moving: u64,
    /// Those stuck, by what is near: steep ground, a structure, or
    /// neither, which leaves the crowd.
    pub stuck_terrain: u64,
    pub stuck_structure: u64,
    pub stuck_crowd: u64,
    /// Units on an attack-move with some way to go.
    pub marching: u64,
    /// Those with hardly a friend near.
    pub alone: u64,
    /// Idle units, and those of them stranded in the field.
    pub idle: u64,
    pub stranded: u64,
}

/// Samples one match.
#[derive(Clone, Debug, Default)]
pub struct Observer {
    pub total: Marches,
    /// Where each unit with somewhere to go stood at the last sample, by
    /// ID.
    last: Vec<(EntityId, Vec2)>,
}

impl Marches {
    pub fn add(&mut self, o: &Self) {
        self.moving += o.moving;
        self.stuck_terrain += o.stuck_terrain;
        self.stuck_structure += o.stuck_structure;
        self.stuck_crowd += o.stuck_crowd;
        self.marching += o.marching;
        self.alone += o.alone;
        self.idle += o.idle;
        self.stranded += o.stranded;
    }
}

impl Observer {
    /// Samples the match, on every [`PERIOD`]th tick.
    pub fn observe(&mut self, sim: &Sim) {
        if !sim.current_tick().is_multiple_of(PERIOD) {
            return;
        }
        let u = sim.units();
        let nav = sim.nav();
        let mut land: Vec<(u8, Vec2)> = Vec::new();
        let mut marching: Vec<(u8, Vec2)> = Vec::new();
        let mut idle: Vec<(u8, Vec2)> = Vec::new();
        let last = std::mem::take(&mut self.last);
        let bases: Vec<(u8, Vec2)> = (sim.structures().owners().iter().copied())
            .zip(sim.structures().footprints().iter().map(|f| f.centre()))
            .collect();
        for i in 0..u.len() {
            let d = u.types()[i].def();
            if d.layer != Layer::Land || d.weapons.is_empty() || d.is_engineer() || d.rail_bound {
                continue;
            }
            let at = u.positions()[i].xy();
            land.push((u.owners()[i], at));
            let holds = u.combat()[i].engaged && u.orders()[i] != Order::Move;
            let Some(goal) = u.targets()[i] else {
                if u.move_states()[i].group == NO_GROUP && !u.combat()[i].engaged {
                    idle.push((u.owners()[i], at));
                }
                continue;
            };
            if holds {
                continue;
            }
            self.last.push((u.ids()[i], at));
            self.total.moving += 1;
            if u.orders()[i] == Order::AttackMove && (goal - at).length() > MARCH_M {
                marching.push((u.owners()[i], at));
            }
            let Ok(k) = last.binary_search_by_key(&u.ids()[i], |e| e.0) else {
                continue;
            };
            // A block that waits for its tail holds its members back.
            let speed = (sim.groups().get(u.move_states()[i].group)).map_or(d.max_speed, |g| {
                g.speed * g.march.as_ref().map_or(1.0, |m| m.pace)
            });
            let full = speed * PERIOD as f32 * TICK_SECONDS;
            if (at - last[k].1).length() >= STUCK_SHARE * full || (goal - at).length() < MARCH_M {
                continue;
            }
            let (x, y) = nav.cell_xy(at);
            let mut near = 0;
            for dy in -NEAR_CELLS..=NEAR_CELLS {
                for dx in -NEAR_CELLS..=NEAR_CELLS {
                    let (x, y) = (x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
                    if x < nav.cols() && y < nav.rows() {
                        near |= nav.flags(y * nav.cols() + x);
                    }
                }
            }
            if near & cell_flags::TERRAIN != 0 {
                self.total.stuck_terrain += 1;
            } else if near & cell_flags::STRUCTURE != 0 {
                self.total.stuck_structure += 1;
            } else {
                self.total.stuck_crowd += 1;
            }
        }
        land.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.x.total_cmp(&b.1.x)));
        self.last.sort_unstable_by_key(|e| e.0);
        let company = |owner: u8, at: Vec2| {
            let from = land.partition_point(|e| (e.0, e.1.x) < (owner, at.x - COMPANY_M));
            land[from..]
                .iter()
                .take_while(|e| e.0 == owner && e.1.x <= at.x + COMPANY_M)
                .filter(|e| (e.1 - at).length() <= COMPANY_M)
                .count()
                - 1
        };
        self.total.marching += marching.len() as u64;
        for (owner, at) in marching {
            self.total.alone += u64::from(company(owner, at) < COMPANY);
        }
        self.total.idle += idle.len() as u64;
        for (owner, at) in idle {
            let far = !(bases.iter()).any(|b| b.0 == owner && (b.1 - at).length() < STRANDED_M);
            self.total.stranded += u64::from(far && company(owner, at) < COMPANY);
        }
    }
}

impl std::fmt::Display for Marches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let share = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        write!(
            f,
            "stuck {:.2}% of moving land units (terrain {:.2}%, structures {:.2}%, crowd {:.2}%); \
             alone {:.1}% of marching ones; stranded {:.2}% of idle ones",
            share(
                self.stuck_terrain + self.stuck_structure + self.stuck_crowd,
                self.moving
            ),
            share(self.stuck_terrain, self.moving),
            share(self.stuck_structure, self.moving),
            share(self.stuck_crowd, self.moving),
            share(self.alone, self.marching),
            share(self.stranded, self.idle),
        )
    }
}
