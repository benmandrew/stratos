//! Markers drawn for orders and the selection:
//!
//! - A short-lived ring where each order lands, coloured by its kind:
//!   green for a move, amber for an attack-move, red with a cross for an
//!   attack, violet for a patrol, blue for a guard, cyan for a build,
//!   teal for a repair, orange for a reclaim and white for a rally point.
//!   Alerts pulse red where the hit was. Both come from the
//!   [`OrderEvent`] and [`AlertEvent`] messages.
//! - The whole job queue of each selected engineer, as a path from the
//!   engineer through each job, with a mark at each: the footprint of a
//!   build, a ring for a repair or reclaim, the circle of an area reclaim
//!   and both ends of a reclaim patrol.
//! - The waypoints still to come for each group of selected units, as a
//!   path from the group through each, coloured by its kind, with a
//!   patrol's loop closed; and a line from guards to what they guard.
//! - Weapon range rings round the selected units and structures, red for
//!   weapons that hit the ground and blue for anti-air, with minimum
//!   ranges fainter. Units massed together share their rings, so a large
//!   selection shows the outline of its reach.

use bevy::prelude::*;
use sim::groups::NO_LOOP;
use sim::units::NO_GROUP;
use sim::{Job, Targets, WaypointKind, Weapon, WeaponKind};

use crate::camera::{RtsCamera, metres_per_px};
use crate::feedback::{AlertEvent, OrderEvent, OrderKind};
use crate::frame::Frame;
use crate::link::HeldGizmos;
use crate::select::Selection;
use crate::{Game, to_world};

/// Seconds an order marker lasts.
const ORDER_SECS: f32 = 0.9;
/// Seconds an alert marker pulses.
const ALERT_SECS: f32 = 3.0;
/// Markers alive at once at most; the oldest go first.
const MAX_MARKERS: usize = 64;
/// Range rings drawn round selected units, at most.
pub const MAX_RINGS: usize = 48;

const MOVE: Color = Color::srgb(0.35, 1.0, 0.45);
const ATTACK_MOVE: Color = Color::srgb(1.0, 0.75, 0.2);
const ATTACK: Color = Color::srgb(1.0, 0.25, 0.2);
const PATROL: Color = Color::srgb(0.8, 0.45, 1.0);
const GUARD: Color = Color::srgb(0.45, 0.6, 1.0);
const BUILD: Color = Color::srgb(0.3, 0.85, 1.0);
const REPAIR: Color = Color::srgb(0.3, 1.0, 0.8);
const RECLAIM: Color = Color::srgb(1.0, 0.6, 0.15);
const RALLY: Color = Color::srgb(0.95, 0.95, 0.95);
const LOAD: Color = Color::srgb(0.75, 1.0, 0.3);
const UNLOAD: Color = Color::srgb(0.95, 0.95, 0.3);
const FERRY: Color = Color::srgb(1.0, 0.45, 0.75);
const RANGE_GROUND: Color = Color::srgba(1.0, 0.35, 0.3, 0.55);
const RANGE_AIR: Color = Color::srgba(0.4, 0.7, 1.0, 0.55);

pub struct MarkersPlugin;

impl Plugin for MarkersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Markers>().add_systems(
            Update,
            (
                (
                    show_markers.run_if(|o: Res<crate::Options>| o.show_markers),
                    add_markers,
                    draw_markers,
                )
                    .chain(),
                draw_range_rings,
                draw_selection_work.in_set(crate::link::UsesGame),
            ),
        );
    }
}

/// `--show-markers`: every 20 frames, an order of each kind in a row
/// across the centre of the view, and an alert below them.
fn show_markers(
    rts: Res<RtsCamera>,
    mut frames: Local<u32>,
    mut orders: MessageWriter<OrderEvent>,
    mut alerts: MessageWriter<AlertEvent>,
) {
    *frames += 1;
    if *frames % 20 != 1 {
        return;
    }
    let kinds = [
        OrderKind::Move,
        OrderKind::AttackMove,
        OrderKind::Attack,
        OrderKind::Patrol,
        OrderKind::Guard,
        OrderKind::Build,
        OrderKind::Repair,
        OrderKind::Reclaim,
        OrderKind::Rally,
        OrderKind::Load,
        OrderKind::Unload,
        OrderKind::Ferry,
    ];
    let step = rts.dist * 0.1;
    for (k, &kind) in kinds.iter().enumerate() {
        let x = (k as f32 - (kinds.len() - 1) as f32 * 0.5) * step;
        orders.write(OrderEvent {
            player: 0,
            kind,
            at: rts.focus + sim::Vec2::new(x, 0.0),
            count: 1,
        });
    }
    alerts.write(AlertEvent {
        player: 0,
        kind: crate::feedback::AlertKind::Base,
        at: rts.focus - sim::Vec2::new(0.0, step * 1.5),
    });
}

/// The colour of an order's marker; stops and cancels get none.
pub fn order_colour(kind: OrderKind) -> Option<Color> {
    Some(match kind {
        OrderKind::Move => MOVE,
        OrderKind::AttackMove => ATTACK_MOVE,
        OrderKind::Attack => ATTACK,
        OrderKind::Patrol => PATROL,
        OrderKind::Guard => GUARD,
        OrderKind::Build => BUILD,
        OrderKind::Repair => REPAIR,
        OrderKind::Reclaim => RECLAIM,
        OrderKind::Rally => RALLY,
        OrderKind::Load => LOAD,
        OrderKind::Unload => UNLOAD,
        OrderKind::Ferry => FERRY,
        OrderKind::Stop | OrderKind::Cancel => return None,
    })
}

#[derive(Clone, Copy, Debug)]
struct Marker {
    at: Vec3,
    colour: Color,
    /// When it appeared, in real seconds.
    born: f32,
    cross: bool,
    alert: bool,
}

impl Marker {
    fn life(&self) -> f32 {
        if self.alert { ALERT_SECS } else { ORDER_SECS }
    }
}

#[derive(Resource, Default)]
struct Markers(Vec<Marker>);

fn add_markers(
    mut orders: MessageReader<OrderEvent>,
    mut alerts: MessageReader<AlertEvent>,
    frame: Res<Frame>,
    time: Res<Time<Real>>,
    mut markers: ResMut<Markers>,
) {
    let Some(map) = frame.heightmap.as_deref() else {
        orders.clear();
        alerts.clear();
        return;
    };
    let now = time.elapsed_secs();
    let ground = |p: sim::Vec2| to_world(p.extend(map.sample(p)));
    for e in orders.read() {
        if let Some(colour) = order_colour(e.kind) {
            markers.0.push(Marker {
                at: ground(e.at),
                colour,
                born: now,
                cross: e.kind == OrderKind::Attack,
                alert: false,
            });
        }
    }
    for e in alerts.read() {
        markers.0.push(Marker {
            at: ground(e.at),
            colour: ATTACK,
            born: now,
            cross: false,
            alert: true,
        });
    }
    markers.0.retain(|m| now - m.born < m.life());
    let n = markers.0.len();
    if n > MAX_MARKERS {
        markers.0.drain(..n - MAX_MARKERS);
    }
}

/// Order markers shrink onto their point and fade; alert markers pulse
/// outwards. Both keep their size on screen at any zoom.
fn draw_markers(
    markers: Res<Markers>,
    time: Res<Time<Real>>,
    camera: Single<(&Camera, &Transform)>,
    mut gizmos: Gizmos,
) {
    if markers.0.is_empty() {
        return;
    }
    let (cam, transform) = *camera;
    let px = metres_per_px(cam);
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let now = time.elapsed_secs();
    for m in &markers.0 {
        let t = ((now - m.born) / m.life()).clamp(0.0, 1.0);
        let per_px = px * transform.translation.distance(m.at);
        let at = Isometry3d::new(m.at + Vec3::Y * 0.5, flat);
        if m.alert {
            for k in 0..2 {
                let phase = (t * 3.0 + k as f32 * 0.5).fract();
                let colour = m.colour.with_alpha((1.0 - phase) * (1.0 - t * 0.5));
                gizmos
                    .circle(at, (8.0 + 40.0 * phase) * per_px, colour)
                    .resolution(24);
            }
            continue;
        }
        let colour = m.colour.with_alpha(1.0 - t * t);
        let r = (22.0 - 14.0 * t) * per_px;
        gizmos.circle(at, r, colour).resolution(20);
        gizmos
            .circle(at, r * 0.35, colour.with_alpha(0.6 * (1.0 - t)))
            .resolution(12);
        if m.cross {
            let d = r * 0.7;
            let y = m.at.y + 0.5;
            let c = Vec3::new(m.at.x, y, m.at.z);
            gizmos.line(c + Vec3::new(-d, 0.0, -d), c + Vec3::new(d, 0.0, d), colour);
            gizmos.line(c + Vec3::new(-d, 0.0, d), c + Vec3::new(d, 0.0, -d), colour);
        }
    }
}

/// The colour of a weapon's range ring.
fn ring_colour(w: &Weapon) -> Color {
    if w.targets == Targets::AIR {
        RANGE_AIR
    } else {
        RANGE_GROUND
    }
}

/// A ring of `radius` metres round `centre` on the ground, with enough
/// segments to look round.
fn ring(gizmos: &mut Gizmos<impl GizmoConfigGroup>, centre: Vec3, radius: f32, colour: Color) {
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let resolution = (radius / 8.0).clamp(32.0, 160.0) as u32;
    gizmos
        .circle(Isometry3d::new(centre, flat), radius, colour)
        .resolution(resolution);
}

/// The weapons that get a range ring: all but bombs, whose range is how
/// far a bomber looks for targets. Twin weapons share a ring.
fn ringed(weapons: &[Weapon]) -> impl Iterator<Item = &Weapon> {
    weapons.iter().enumerate().filter_map(|(k, w)| {
        let twin = weapons[..k]
            .iter()
            .any(|o| o.range == w.range && ring_colour(o) == ring_colour(w));
        (!twin && w.kind != WeaponKind::Bomb).then_some(w)
    })
}

/// Each weapon's range, and its minimum range if any, round `centre`.
fn weapon_rings(gizmos: &mut Gizmos<impl GizmoConfigGroup>, centre: Vec3, weapons: &[Weapon]) {
    for w in ringed(weapons) {
        let colour = ring_colour(w);
        ring(gizmos, centre, w.range, colour);
        if w.min_range > 0.0 {
            ring(gizmos, centre, w.min_range, colour.with_alpha(0.25));
        }
    }
}

/// Rings of one range and colour whose centres share a cell this fraction
/// of the range across are drawn once, so a massed selection shows the
/// outline of its reach instead of a ring per unit.
const RING_CELL: f32 = 0.5;
/// Selections of more units than this get faint rings, merged over cells
/// [`RING_CELL_MASSED`] of the range across, so their rings do not cover
/// the screen.
const RING_FULL_UNITS: usize = 8;
const RING_CELL_MASSED: f32 = 1.5;
/// The faintest a massed selection's rings get, as a fraction of their
/// usual opacity.
const RING_MIN_FADE: f32 = 0.45;

/// How rings are drawn for `n` selected units: the cell size as a
/// fraction of the range, and the fraction of their usual opacity.
fn ring_style(n: usize) -> (f32, f32) {
    if n <= RING_FULL_UNITS {
        (RING_CELL, 1.0)
    } else {
        let fade = (RING_FULL_UNITS as f32 / n as f32)
            .sqrt()
            .max(RING_MIN_FADE);
        (RING_CELL_MASSED, fade)
    }
}

/// The cell a ring of `range` round `p` falls in, for cells `cell` of the
/// range across.
fn ring_cell(range: f32, cell: f32, p: Vec2) -> (i32, i32) {
    let size = (range * cell).max(10.0);
    ((p.x / size).floor() as i32, (p.y / size).floor() as i32)
}

/// Range rings round the selected units, where they are drawn: one per
/// weapon range and [`ring_cell`], at most [`MAX_RINGS`], and fainter and
/// fewer for a large selection (see [`ring_style`]).
fn draw_range_rings(
    selection: Res<Selection>,
    frame: Res<Frame>,
    fixed: Res<Time<Fixed>>,
    mut gizmos: Gizmos,
) {
    if selection.ids.is_empty() {
        return;
    }
    let Some(map) = frame.heightmap.as_deref() else {
        return;
    };
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = &frame.units;
    let chosen = |i: usize| units.shown[i] && selection.ids.contains(&units.ids[i]);
    let (cell, fade) = ring_style((0..units.len()).filter(|&i| chosen(i)).count());
    // Range bits, anti-air, and cell of each ring drawn.
    let mut drawn: Vec<(u32, bool, (i32, i32))> = Vec::new();
    for i in 0..units.len() {
        if drawn.len() >= MAX_RINGS {
            break;
        }
        if !chosen(i) {
            continue;
        }
        let p = units.drawn(i, f);
        let ground = Vec3::new(p.x, map.sample(crate::to_ground(p)) + 1.0, p.z);
        for w in ringed(units.types[i].def().weapons) {
            let key = (
                w.range.to_bits(),
                w.targets == Targets::AIR,
                ring_cell(w.range, cell, Vec2::new(p.x, p.z)),
            );
            if drawn.contains(&key) {
                continue;
            }
            drawn.push(key);
            let colour = ring_colour(w);
            let alpha = colour.alpha();
            ring(
                &mut gizmos,
                ground,
                w.range,
                colour.with_alpha(alpha * fade),
            );
            if w.min_range > 0.0 {
                ring(
                    &mut gizmos,
                    ground,
                    w.min_range,
                    colour.with_alpha(0.25 * fade),
                );
            }
        }
    }
}

/// The selected engineers' job queues, the selected units' waypoints and
/// guard lines, and range rings round the selected structures.
fn draw_selection_work(
    selection: Res<Selection>,
    game: Res<Game>,
    rts: Res<RtsCamera>,
    mut gizmos: Gizmos<HeldGizmos>,
) {
    if selection.is_empty() {
        return;
    }
    let map = game.sim.heightmap();
    let ground = |p: sim::Vec2| to_world(p.extend(map.sample(p))) + Vec3::Y * 2.0;
    let s = game.sim.structures();
    for j in selection.structure_rows(&game) {
        let def = s.types()[j].def();
        if !def.weapons.is_empty() && s.is_complete(j) {
            let c = ground(s.footprints()[j].centre());
            weapon_rings(&mut gizmos, c, def.weapons);
        }
    }
    let units = game.sim.units();
    let w = game.sim.wrecks();
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    // Marks keep a size on screen at strategic zoom, and their size in
    // metres close up.
    let mark = if rts.is_strategic() {
        rts.dist * 0.006
    } else {
        6.0
    };
    let rows = selection.unit_rows(&game);
    draw_plans(&game, &rows, mark, &mut gizmos);
    draw_carry_jobs(&game, &rows, mark, &mut gizmos);
    for i in rows {
        let jobs = &units.work()[i].jobs;
        if jobs.is_empty() {
            continue;
        }
        let mut from = to_world(units.positions()[i]) + Vec3::Y * 2.0;
        for job in jobs {
            let (at, colour) = match *job {
                Job::Build { footprint, .. } => {
                    let (lo, hi) = footprint.bounds();
                    let c = ground(footprint.centre());
                    gizmos.rect(
                        Isometry3d::new(c, flat),
                        Vec2::new(hi.x - lo.x, hi.y - lo.y),
                        BUILD.with_alpha(0.8),
                    );
                    (c, BUILD)
                }
                Job::Repair(target) => {
                    let p = match target {
                        sim::Target::Unit(h) => {
                            units.dense_index(h).map(|k| units.positions()[k].xy())
                        }
                        sim::Target::Structure(h) => {
                            s.dense_index(h).map(|k| s.footprints()[k].centre())
                        }
                    };
                    let Some(p) = p else {
                        continue;
                    };
                    let c = ground(p);
                    gizmos
                        .circle(Isometry3d::new(c, flat), mark, REPAIR)
                        .resolution(12);
                    (c, REPAIR)
                }
                Job::Reclaim(h) => {
                    let Some(k) = w.dense_index(h) else {
                        continue;
                    };
                    let c = ground(w.positions()[k].xy());
                    gizmos
                        .circle(Isometry3d::new(c, flat), mark, RECLAIM)
                        .resolution(12);
                    (c, RECLAIM)
                }
                Job::AreaReclaim { centre, radius, .. } => {
                    let c = ground(centre);
                    ring(&mut gizmos, c, radius, RECLAIM.with_alpha(0.7));
                    (c, RECLAIM)
                }
                Job::PatrolReclaim { a, b, .. } => {
                    let (a, b) = (ground(a), ground(b));
                    gizmos.line(a, b, RECLAIM.with_alpha(0.7));
                    for end in [a, b] {
                        gizmos
                            .circle(Isometry3d::new(end, flat), mark, RECLAIM)
                            .resolution(12);
                    }
                    (a, RECLAIM)
                }
            };
            gizmos.line(from, at, colour.with_alpha(0.6));
            from = at;
        }
    }
}

/// For each selected transport with jobs, a line from it through each
/// job: a ring where it loads or unloads, and for a ferry route the line
/// from pick-up to drop-off with a ring at each end, the drop-off's
/// doubled.
fn draw_carry_jobs(game: &Game, rows: &[usize], mark: f32, gizmos: &mut Gizmos<HeldGizmos>) {
    let units = game.sim.units();
    let carried = game.sim.transports();
    let map = game.sim.heightmap();
    let ground = |p: sim::Vec2| to_world(p.extend(map.sample(p))) + Vec3::Y * 2.0;
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let circle = |gizmos: &mut Gizmos<HeldGizmos>, c: Vec3, r: f32, colour: Color| {
        gizmos
            .circle(Isometry3d::new(c, flat), r, colour)
            .resolution(16);
    };
    for &i in rows {
        if !units.types()[i].def().is_transport() {
            continue;
        }
        let Some(e) = carried.get(units.ids()[i]) else {
            continue;
        };
        let mut from = to_world(units.positions()[i]);
        for job in &e.jobs {
            match *job {
                sim::CarryJob::Load { at, .. } => {
                    let c = ground(at);
                    circle(gizmos, c, mark * 2.0, LOAD);
                    gizmos.line(from, c, LOAD.with_alpha(0.6));
                    from = c;
                }
                sim::CarryJob::Unload { at } => {
                    let c = ground(at);
                    circle(gizmos, c, mark * 2.0, UNLOAD);
                    gizmos.line(from, c, UNLOAD.with_alpha(0.6));
                    from = c;
                }
                sim::CarryJob::Ferry {
                    pickup,
                    dropoff,
                    outbound,
                    ..
                } => {
                    let (a, b) = (ground(pickup), ground(dropoff));
                    gizmos.line(a, b, FERRY.with_alpha(0.7));
                    circle(gizmos, a, mark * 2.0, FERRY);
                    circle(gizmos, b, mark * 2.0, FERRY);
                    circle(gizmos, b, mark * 2.6, FERRY);
                    let next = if outbound { b } else { a };
                    gizmos.line(from, next, FERRY.with_alpha(0.4));
                }
            }
        }
    }
}

/// The colour of a waypoint's path and mark.
fn waypoint_colour(kind: WaypointKind) -> Color {
    match kind {
        WaypointKind::Move => MOVE,
        WaypointKind::AttackMove => ATTACK_MOVE,
        WaypointKind::Patrol => PATROL,
    }
}

/// For each group with selected members, a path from the members' centre
/// through the waypoints still to come, with a patrol's loop closed, when
/// more than one is left; and for guards, a line to what they guard with
/// a ring round it.
fn draw_plans(game: &Game, rows: &[usize], mark: f32, gizmos: &mut Gizmos<HeldGizmos>) {
    let units = game.sim.units();
    let s = game.sim.structures();
    let map = game.sim.heightmap();
    let ground = |p: sim::Vec2| to_world(p.extend(map.sample(p))) + Vec3::Y * 2.0;
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    // Selected members' positions summed, and their count, by group.
    let mut groups: Vec<(u32, sim::Vec2, f32)> = Vec::new();
    for &i in rows {
        let g = units.move_states()[i].group;
        if g == NO_GROUP {
            continue;
        }
        let p = units.positions()[i].xy();
        match groups.iter_mut().find(|e| e.0 == g) {
            Some(e) => {
                e.1 += p;
                e.2 += 1.0;
            }
            None => groups.push((g, p, 1.0)),
        }
    }
    for (id, sum, n) in groups {
        let Some(g) = game.sim.groups().get(id) else {
            continue;
        };
        let centre = ground(sum / n);
        if let Some(t) = g.guard {
            let at = match t {
                sim::Target::Unit(h) => units.dense_index(h).map(|k| units.positions()[k].xy()),
                sim::Target::Structure(h) => s.dense_index(h).map(|k| s.footprints()[k].centre()),
            };
            if let Some(at) = at {
                let c = ground(at);
                gizmos.line(centre, c, GUARD.with_alpha(0.6));
                gizmos
                    .circle(Isometry3d::new(c, flat), mark * 2.0, GUARD)
                    .resolution(16);
            }
            continue;
        }
        if !g.has_next() {
            continue;
        }
        let mut from = centre;
        for w in g.remaining() {
            let at = ground(w.pos);
            let colour = waypoint_colour(w.kind);
            gizmos.line(from, at, colour.with_alpha(0.6));
            gizmos
                .circle(Isometry3d::new(at, flat), mark, colour)
                .resolution(12);
            from = at;
        }
        if g.loop_start != NO_LOOP {
            let first = usize::from(g.loop_start.max(g.current));
            if let Some(w) = g.plan.get(first) {
                gizmos.line(from, ground(w.pos), PATROL.with_alpha(0.6));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_order_that_lands_somewhere_has_its_own_colour() {
        let kinds = [
            OrderKind::Move,
            OrderKind::AttackMove,
            OrderKind::Attack,
            OrderKind::Patrol,
            OrderKind::Guard,
            OrderKind::Build,
            OrderKind::Repair,
            OrderKind::Reclaim,
            OrderKind::Rally,
            OrderKind::Load,
            OrderKind::Unload,
            OrderKind::Ferry,
        ];
        let colours: Vec<Color> = kinds.iter().filter_map(|&k| order_colour(k)).collect();
        assert_eq!(colours.len(), kinds.len());
        for (a, ca) in colours.iter().enumerate() {
            for cb in &colours[a + 1..] {
                assert_ne!(ca, cb);
            }
        }
        assert_eq!(order_colour(OrderKind::Stop), None);
    }

    #[test]
    fn massed_units_share_rings_and_bombs_get_none() {
        let near = ring_cell(200.0, RING_CELL, Vec2::new(5.0, 5.0));
        assert_eq!(ring_cell(200.0, RING_CELL, Vec2::new(30.0, 40.0)), near);
        assert_ne!(ring_cell(200.0, RING_CELL, Vec2::new(300.0, 5.0)), near);
        assert_ne!(ring_cell(200.0, RING_CELL, Vec2::new(-5.0, 5.0)), near);
        // A massed selection merges rings over wider cells.
        let massed = ring_cell(200.0, RING_CELL_MASSED, Vec2::new(5.0, 5.0));
        assert_eq!(
            ring_cell(200.0, RING_CELL_MASSED, Vec2::new(250.0, 5.0)),
            massed
        );
        let bomber = sim::UnitTypeId::LIGHT_BOMBER.def();
        assert_eq!(ringed(bomber.weapons).count(), 0);
        let tank = sim::UnitTypeId::LIGHT_TANK.def();
        assert_eq!(ringed(tank.weapons).count(), 1);
    }

    #[test]
    fn large_selections_get_fainter_fewer_rings() {
        assert_eq!(ring_style(1), (RING_CELL, 1.0));
        assert_eq!(ring_style(RING_FULL_UNITS), (RING_CELL, 1.0));
        let (cell, fade) = ring_style(RING_FULL_UNITS * 2);
        assert!(cell > RING_CELL && fade < 1.0);
        let mut last = 1.0;
        for n in [10, 20, 50, 200, 2_000] {
            let fade = ring_style(n).1;
            assert!(fade <= last && fade >= RING_MIN_FADE);
            last = fade;
        }
        assert_eq!(ring_style(2_000).1, RING_MIN_FADE);
    }
}
