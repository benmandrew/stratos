//! What is drawn every frame, copied from the game once per tick.
//!
//! The game spends part of each tick on the simulation thread (see
//! [`crate::link`]), so systems that draw every frame read this snapshot
//! instead. It holds each unit's previous and current state, so drawing
//! can interpolate between them, and the projectiles, beams and falling
//! aircraft the viewpoint sees.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use sim::unit_types::MAX_WEAPONS;
use sim::{Heightmap, Layer, UnitTypeId, WeaponKind};

use crate::intel::Viewpoint;
use crate::link::{TickWindow, UsesGame};
use crate::{Game, to_world};

pub struct FramePlugin;

impl Plugin for FramePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Frame>()
            .init_resource::<FrameStale>()
            .add_systems(
                FixedUpdate,
                snapshot.in_set(TickWindow::Read).in_set(Snapshot),
            )
            .add_systems(
                PreUpdate,
                refresh.in_set(UsesGame).after(crate::link::InputWait),
            );
    }
}

/// Taking the snapshot after a tick. Systems in [`TickWindow::Read`] that
/// read the [`Frame`] run after it.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Snapshot;

/// Whether the game has changed outside a fixed step, so the snapshot is
/// taken again.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameStale {
    /// The snapshot is up to date.
    Fresh,
    /// The game ran a tick, a single step while paused.
    Stepped,
    /// The game was replaced by a load or a seek, or there is no snapshot
    /// yet: nothing from before carries over.
    #[default]
    Reset,
}

/// The snapshot. Rows of `units` follow the game's dense unit rows as of
/// `tick`.
#[derive(Resource, Default)]
pub struct Frame {
    /// The tick the snapshot was taken after, if one has been.
    pub tick: Option<u32>,
    /// How many times the game has been replaced. Systems that keep state
    /// from tick to tick drop it when this changes.
    pub resets: u32,
    /// The heightmap, which does not change during a match.
    pub heightmap: Option<Arc<Heightmap>>,
    pub units: FrameUnits,
    /// Projectiles the viewpoint sees.
    pub shots: Vec<FrameShot>,
    /// Beams fired in the last tick that the viewpoint sees.
    pub beams: Vec<FrameBeam>,
    /// Dead aircraft falling: the viewpoint's own, and others where it
    /// sees them at the end of the tick.
    pub falls: Vec<sim::Fall>,
    /// Lattice's track and trains.
    pub rail: crate::rail::FrameRail,
}

impl Frame {
    /// Seconds from the start of `fall` to where it is drawn, at
    /// fraction `f` of the way through the tick: as units, a tick behind
    /// the snapshot, so the hull goes on from where the unit was drawn.
    pub fn fall_time(&self, fall: &sim::Fall, f: f32) -> f32 {
        let last = self.tick.unwrap_or(0).saturating_sub(1);
        fall.time_after(last) - (1.0 - f) * sim::TICK_SECONDS
    }
}

#[derive(Default)]
pub struct FrameUnits {
    pub ids: Vec<u64>,
    pub types: Vec<UnitTypeId>,
    pub owners: Vec<u8>,
    /// World positions before and after the tick.
    pub prev: Vec<Vec3>,
    pub cur: Vec<Vec3>,
    /// Headings before and after the tick, in radians.
    pub prev_headings: Vec<f32>,
    pub headings: Vec<f32>,
    /// Velocity over the tick, in the simulation's frame, and turn rate,
    /// for banking and pitching aircraft.
    pub vel: Vec<sim::Vec3>,
    pub yaw_rates: Vec<f32>,
    pub health: Vec<f32>,
    /// Whether the viewpoint shows the unit.
    pub shown: Vec<bool>,
    /// Where each unit is going, if anywhere.
    pub goals: Vec<Option<Vec3>>,
    /// The bearing to each unit's weapon target, if it has one.
    pub aims: Vec<Option<f32>>,
    /// How hard each unit's guns kicked in the tick, from 0 to 1.
    pub kicks: Vec<f32>,
    /// Ticks until each weapon can fire again.
    reloads: Vec<[u16; MAX_WEAPONS]>,
}

/// How hard the guns of a unit of type `t` kick in a tick that took its
/// weapons' reload counters from `before` to `after`: a counter that went
/// up has fired. Only guns kick, and quick-firing ones less.
fn kick(t: UnitTypeId, before: [u16; MAX_WEAPONS], after: [u16; MAX_WEAPONS]) -> f32 {
    const FULL_RELOAD_TICKS: f32 = 12.0;
    let guns = t.def().weapons.iter().zip(before.iter().zip(&after));
    guns.filter(|(w, (before, after))| {
        after > before
            && matches!(
                w.kind,
                WeaponKind::Direct | WeaponKind::Ballistic | WeaponKind::Slug
            )
    })
    .map(|(w, _)| (f32::from(w.reload_ticks()) / FULL_RELOAD_TICKS).min(1.0))
    .fold(0.0, f32::max)
}

impl FrameUnits {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Row `i`'s position at fraction `f` of the way through the tick.
    pub fn drawn(&self, i: usize, f: f32) -> Vec3 {
        self.prev[i].lerp(self.cur[i], f)
    }

    pub fn is_air(&self, i: usize) -> bool {
        self.types[i].def().layer == Layer::Air
    }

    /// The row passing `ok` whose screen point, from `screen`, lies nearest
    /// `cursor` and within `max` pixels.
    pub fn nearest_on_screen(
        &self,
        ok: impl Fn(usize) -> bool,
        screen: impl Fn(usize) -> Option<Vec2>,
        cursor: Vec2,
        max: f32,
    ) -> Option<usize> {
        (0..self.len())
            .filter(|&i| ok(i))
            .filter_map(|i| Some((i, screen(i)?.distance(cursor))))
            .filter(|&(_, d)| d <= max)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

pub struct FrameShot {
    pub prev: Vec3,
    pub cur: Vec3,
    /// Unit direction of flight.
    pub dir: Vec3,
    pub owner: u8,
    pub kind: WeaponKind,
    /// A long-range shell, drawn at every zoom.
    pub long: bool,
}

pub struct FrameBeam {
    pub from: Vec3,
    pub to: Vec3,
    pub owner: u8,
}

/// Takes the snapshot after each tick.
fn snapshot(
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
    mut frame: ResMut<Frame>,
    mut stale: ResMut<FrameStale>,
) {
    retake(&game, *viewpoint, &mut frame, &mut stale);
}

/// Takes the snapshot again when the game has changed outside a tick, or
/// the viewpoint has changed. Between ticks the game may already hold the
/// next tick; a new viewpoint then waits for the next snapshot, so units
/// do not jump a tick ahead and back.
fn refresh(
    game: Res<Game>,
    viewpoint: Res<Viewpoint>,
    mut frame: ResMut<Frame>,
    mut stale: ResMut<FrameStale>,
) {
    let same_tick = frame.tick == Some(game.sim.current_tick());
    if *stale != FrameStale::Fresh || (viewpoint.is_changed() && same_tick) {
        retake(&game, *viewpoint, &mut frame, &mut stale);
    }
}

/// Takes the snapshot, first forgetting the last one after a reset.
fn retake(game: &Game, viewpoint: Viewpoint, frame: &mut Frame, stale: &mut FrameStale) {
    if *stale == FrameStale::Reset {
        frame.units.ids.clear();
        frame.units.headings.clear();
        frame.rail.riders.clear();
        frame.resets += 1;
    }
    take(game, viewpoint, frame);
    *stale = FrameStale::Fresh;
}

fn take(game: &Game, viewpoint: Viewpoint, frame: &mut Frame) {
    let sim = &game.sim;
    frame.tick = Some(sim.current_tick());
    if frame.heightmap.is_none() {
        frame.heightmap = Some(sim.shared_heightmap());
    }
    let map = sim.heightmap();
    let units = sim.units();
    let u = &mut frame.units;
    // Headings and reloads before the tick, by unit, from the last snapshot.
    let before: HashMap<u64, (f32, [u16; MAX_WEAPONS])> = u
        .ids
        .iter()
        .copied()
        .zip(u.headings.iter().copied().zip(u.reloads.iter().copied()))
        .collect();
    let n = units.len();
    u.ids.clear();
    u.ids.extend(units.ids().iter().map(|id| id.0));
    u.types.clear();
    u.types.extend_from_slice(units.types());
    u.owners.clear();
    u.owners.extend_from_slice(units.owners());
    u.prev.clear();
    u.prev
        .extend(units.prev_positions().iter().map(|&p| to_world(p)));
    u.cur.clear();
    u.cur.extend(units.positions().iter().map(|&p| to_world(p)));
    u.headings.clear();
    u.headings.extend_from_slice(units.headings());
    u.prev_headings.clear();
    u.prev_headings
        .extend((0..n).map(|i| before.get(&u.ids[i]).map_or(u.headings[i], |b| b.0)));
    u.reloads.clear();
    u.reloads
        .extend(units.combat().iter().map(|c| c.weapons.map(|w| w.reload)));
    u.kicks.clear();
    u.kicks.extend((0..n).map(|i| {
        before
            .get(&u.ids[i])
            .map_or(0.0, |b| kick(u.types[i], b.1, u.reloads[i]))
    }));
    u.vel.clear();
    u.vel.extend_from_slice(units.velocities());
    u.yaw_rates.clear();
    u.yaw_rates.extend_from_slice(units.yaw_rates());
    u.health.clear();
    u.health.extend_from_slice(units.health());
    u.shown.clear();
    u.shown.extend((0..n).map(|i| viewpoint.shows_unit(sim, i)));
    u.goals.clear();
    u.goals.extend(
        units
            .targets()
            .iter()
            .map(|t| t.map(|t| to_world(t.extend(map.sample(t))))),
    );
    u.aims.clear();
    u.aims.extend((0..n).map(|i| {
        let p = units.positions()[i];
        crate::view::aim(sim, &units.combat()[i], sim::Vec2::new(p.x, p.y))
    }));

    let p = sim.projectiles();
    frame.shots.clear();
    for k in 0..p.len() {
        let def = p.weapons()[k].def();
        if matches!(def.kind, WeaponKind::Instant { .. } | WeaponKind::Slug) {
            continue;
        }
        let own = viewpoint.0 == Some(p.owners()[k]);
        if !own && !viewpoint.sees(sim, p.positions()[k].xy()) {
            continue;
        }
        let prev = to_world(p.prev_positions()[k]);
        let cur = to_world(p.positions()[k]);
        let step = cur - prev;
        let dir = if step.length_squared() > 1e-6 {
            step.normalize()
        } else {
            to_world(p.velocities()[k]).normalize_or_zero()
        };
        frame.shots.push(FrameShot {
            prev,
            cur,
            dir,
            owner: p.owners()[k],
            kind: def.kind,
            long: def.range > sim::unit_types::LONG_RANGE_M,
        });
    }

    frame.falls.clear();
    let last = sim.current_tick().saturating_sub(1);
    frame.falls.extend(sim.falls().iter().copied().filter(|f| {
        let now = f.pos_at(f.time_after(last), map);
        viewpoint.0 == Some(f.owner) || viewpoint.sees(sim, now.xy())
    }));

    frame.rail.take(sim, viewpoint);

    frame.beams.clear();
    for b in sim.beams() {
        let seen = viewpoint.0 == Some(b.owner)
            || viewpoint.sees(sim, b.from.xy())
            || viewpoint.sees(sim, b.to.xy());
        if seen {
            frame.beams.push(FrameBeam {
                from: to_world(b.from),
                to: to_world(b.to),
                owner: b.owner,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guns_kick_as_they_fire() {
        let tank = UnitTypeId::LIGHT_TANK;
        assert!(kick(tank, [0; 2], [15, 0]) > 0.0);
        assert_eq!(kick(tank, [9, 0], [8, 0]), 0.0, "reloading");
        assert_eq!(kick(tank, [0; 2], [0; 2]), 0.0, "ready");
        assert_eq!(kick(UnitTypeId::MISSILE_LAUNCHER, [0; 2], [30, 0]), 0.0);
        // Row lengths follow the units.
        let mut game = Game::demo();
        game.step();
        let mut frame = Frame::default();
        take(&game, Viewpoint(None), &mut frame);
        take(&game, Viewpoint(None), &mut frame);
        assert_eq!(frame.units.kicks, vec![0.0; frame.units.len()]);
    }

    #[test]
    fn nearest_on_screen_picks_from_the_snapshot_rows() {
        let mut game = Game::demo();
        while game.sim.units().len() < 3 {
            game.step();
        }
        let mut frame = Frame::default();
        take(&game, Viewpoint(None), &mut frame);
        let u = &frame.units;
        let n = u.len();
        // Lay the rows out on a line, 10 px apart.
        let screen = |i: usize| Some(Vec2::new(i as f32 * 10.0, 0.0));
        let all = |_| true;
        assert_eq!(
            u.nearest_on_screen(all, screen, Vec2::new(12.0, 0.0), 5.0),
            Some(1)
        );
        assert_eq!(
            u.nearest_on_screen(|i| i != 1, screen, Vec2::new(12.0, 0.0), 5.0),
            None
        );
        assert_eq!(
            u.nearest_on_screen(|i| i != 1, screen, Vec2::new(12.0, 0.0), 9.0),
            Some(2)
        );
        // A pick past the last row returns that row: the search covers the
        // snapshot's rows only, however many units the game holds by now.
        let far = Vec2::new(n as f32 * 10.0, 0.0);
        assert_eq!(u.nearest_on_screen(all, screen, far, 1.0e9), Some(n - 1));
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn snapshots_carry_headings_by_unit() {
        let mut game = Game::demo();
        while game.sim.current_tick() < 3_000 {
            game.step();
        }
        let mut frame = Frame::default();
        take(&game, Viewpoint(None), &mut frame);
        let before: HashMap<u64, f32> = frame
            .units
            .ids
            .iter()
            .copied()
            .zip(frame.units.headings.iter().copied())
            .collect();
        game.step();
        take(&game, Viewpoint(None), &mut frame);
        let u = &frame.units;
        assert_eq!(frame.tick, Some(game.sim.current_tick()));
        assert!(u.len() > 10, "the demo has armies: {}", u.len());
        for i in 0..u.len() {
            let expected = before.get(&u.ids[i]).copied().unwrap_or(u.headings[i]);
            assert_eq!(u.prev_headings[i], expected, "unit {}", u.ids[i]);
            assert!(u.shown[i], "the all-seeing viewpoint shows every unit");
        }
        // Every column has a row per unit.
        let n = u.len();
        for len in [
            u.types.len(),
            u.owners.len(),
            u.prev.len(),
            u.cur.len(),
            u.prev_headings.len(),
            u.headings.len(),
            u.health.len(),
            u.shown.len(),
            u.goals.len(),
            u.aims.len(),
        ] {
            assert_eq!(len, n);
        }
    }
}
