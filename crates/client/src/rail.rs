//! Lattice's rail network: its track, and the trains on it.
//!
//! After each tick the network and the riders that the viewpoint may see,
//! its own or every player's to a spectator who sees all, are copied into
//! the [`Frame`](crate::frame::Frame). Track is laid in pieces of one mesh
//! along each link, each pitched to follow the ground, and is worked out
//! again only when the network changes. A rider is a wagon, because the
//! hub sends units off 5 m apart, nearer together than a tank is long; the
//! first of a run is an engine.
//!
//! At strategic zoom the lines of [`crate::faction_panel`] stand for both.

use std::f32::consts::PI;

use bevy::camera::primitives::Frustum;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use sim::{Faction, Heightmap, Sim};

use crate::camera::RtsCamera;
use crate::frame::Frame;
use crate::instancing::{Attitude, Batch, BatchKind, Instance, InstanceBatches};
use crate::intel::Viewpoint;
use crate::lighting::{CascadeDepths, fit_cascades, shadow_length};
use crate::models::ModelAssets;
use crate::models::lattice::track::{PIECE_M, SHORT_M, WAGON_M};
use crate::to_world;
use crate::view::{Staged, cull};

pub struct RailPlugin;

impl Plugin for RailPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RailViews>()
            .add_systems(Update, fill)
            .add_systems(
                PostUpdate,
                cull_rail
                    .after(bevy::camera::visibility::VisibilitySystems::UpdateFrusta)
                    .after(fit_cascades),
            );
    }
}

/// Beyond this far from the camera, in metres, track draws its low-detail
/// mesh.
const TRACK_FAR_M: f32 = 600.0;
/// How far the eye moves, in metres, before detail levels are set again.
const REFILL_MOVE_M: f32 = 20.0;
/// A rider further than this behind the one ahead heads a train of its
/// own, in metres.
const TRAIN_GAP_M: f32 = 2.5 * WAGON_M;
/// Radius of a sphere about a wagon's or an engine's origin that holds its
/// mesh, in metres.
pub const TRAIN_RADIUS_M: f32 = 6.5;
/// Track comes down from a structure's base to the ground over this
/// distance, in metres.
const RAMP_M: f32 = 15.0;

/// A node of the network.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameNode {
    pos: sim::Vec2,
    /// Height of its base, and half the side of its footprint.
    base: f32,
    half: f32,
    /// Whether track stops at the edge of its footprint, as at all but
    /// junctions, which it crosses.
    edge: bool,
}

/// The track between two nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameLink {
    a: FrameNode,
    b: FrameNode,
    owner: u8,
    linked: bool,
}

/// A unit on the rails.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRider {
    id: u64,
    owner: u8,
    prev: Vec3,
    cur: Vec3,
    prev_yaw: f32,
    yaw: f32,
    prev_pitch: f32,
    pitch: f32,
    /// Whether it heads a train.
    first: bool,
}

/// The rail that the viewpoint sees, as of the frame's tick.
#[derive(Default)]
pub struct FrameRail {
    pub links: Vec<FrameLink>,
    /// Changes whenever the links do.
    pub version: u32,
    pub riders: Vec<FrameRider>,
    /// The tick the riders were last read after.
    tick: u32,
}

/// Height of the bottom of track at `p`: the ground, raised to the base of
/// any node near it.
fn height<'a>(
    map: &Heightmap,
    p: sim::Vec2,
    nodes: impl IntoIterator<Item = &'a FrameNode>,
) -> f32 {
    let ground = map.sample(p);
    nodes.into_iter().fold(ground, |h, n| {
        // From the edge of its square, where the track starts.
        let d = p - n.pos;
        let share = (d.x.abs().max(d.y.abs()) - n.half) / RAMP_M;
        if share >= 1.0 {
            return h;
        }
        h.max(n.base + (ground - n.base) * share.max(0.0))
    })
}

impl FrameRail {
    /// Copies the rail of the viewpoint's player, or of every player to a
    /// spectator who sees all. Riders move from where they were last time.
    pub fn take(&mut self, sim: &Sim, viewpoint: Viewpoint) {
        let map = sim.heightmap();
        let players = match viewpoint.0 {
            Some(me) => me..=me,
            None => 0..=sim::MAX_PLAYERS as u8 - 1,
        };
        let mut links = Vec::new();
        let before: HashMap<u64, FrameRider> = self.riders.iter().map(|r| (r.id, *r)).collect();
        self.riders.clear();
        // A new viewpoint reads the same tick again.
        let again = self.tick == sim.current_tick();
        self.tick = sim.current_tick();
        for owner in players.filter(|&p| sim.faction(p) == Faction::Lattice) {
            let view = sim.view_for(owner);
            let rail = view.rail();
            let s = sim.structures();
            let nodes: Vec<FrameNode> = rail
                .nodes
                .iter()
                .map(|n| {
                    let j = s.dense_index(n.structure);
                    let kind = j.map(|j| s.types()[j].def().kind);
                    FrameNode {
                        pos: n.pos,
                        base: j.map_or_else(|| map.sample(n.pos), |j| s.heights()[j]),
                        half: j.map_or(0.0, |j| s.types()[j].def().size_m() * 0.5),
                        edge: kind != Some(sim::StructureKind::RailJunction),
                    }
                })
                .collect();
            links.extend(rail.links.iter().map(|&(a, b)| FrameLink {
                a: nodes[a as usize],
                b: nodes[b as usize],
                owner,
                linked: rail.nodes[a as usize].linked,
            }));
            self.take_riders(&view, owner, map, &nodes, &before, again);
        }
        if links != self.links {
            self.links = links;
            self.version += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn take_riders(
        &mut self,
        view: &sim::PlayerView,
        owner: u8,
        map: &Heightmap,
        nodes: &[FrameNode],
        before: &HashMap<u64, FrameRider>,
        again: bool,
    ) {
        // Riders that wait at a node all stand on its centre: one is drawn.
        let mut taken: HashSet<[u32; 2]> = HashSet::default();
        // In a trip each rider follows the one that boarded before it.
        let mut ahead: Option<sim::Vec2> = None;
        for r in view.riders() {
            let gap = ahead.map_or(f32::INFINITY, |p| (p - r.pos).length());
            ahead = Some(r.pos);
            if !taken.insert([r.pos.x, r.pos.y].map(f32::to_bits)) {
                continue;
            }
            let at = |p: sim::Vec2| to_world(p.extend(height(map, p, nodes)));
            let cur = at(r.pos);
            let id = r.unit.id.0;
            let was = before.get(&id);
            // It faces along its link, whether or not it moved.
            let d = r.to - r.from;
            let len = d.length();
            let (yaw, pitch) = if len > 0.1 {
                let half = d * (WAGON_M * 0.5 / len);
                let rise = at(r.pos + half).y - at(r.pos - half).y;
                (d.y.atan2(d.x), rise.atan2(WAGON_M))
            } else {
                was.map_or((0.0, 0.0), |w| (w.yaw, w.pitch))
            };
            let (prev, prev_yaw, prev_pitch) = match was {
                None => (cur, yaw, pitch),
                Some(w) if again => (w.prev, w.prev_yaw, w.prev_pitch),
                Some(w) => {
                    // One that has just set off, or turned back, faces its
                    // way at once instead of turning on the track.
                    let turned = (yaw - w.yaw + PI).rem_euclid(2.0 * PI) - PI;
                    let at_once = w.prev == w.cur || turned.abs() > 0.75 * PI;
                    (w.cur, if at_once { yaw } else { w.yaw }, w.pitch)
                }
            };
            self.riders.push(FrameRider {
                id,
                owner,
                prev,
                cur,
                prev_yaw,
                yaw,
                prev_pitch,
                pitch,
                first: gap > TRAIN_GAP_M,
            });
        }
    }
}

/// The middle of the crowd of riders with the most others within 60 m, or
/// a hub if no unit is riding: where `--focus rail` starts the camera.
pub fn focus(sim: &Sim) -> Option<sim::Vec2> {
    let lattice = || (0..sim::MAX_PLAYERS as u8).filter(|&p| sim.faction(p) == Faction::Lattice);
    let riders: Vec<sim::Vec2> = lattice()
        .flat_map(|p| sim.view_for(p).riders().map(|r| r.pos).collect::<Vec<_>>())
        .collect();
    let crowd = |p: &sim::Vec2| {
        let near = riders.iter().filter(|q| (**q - *p).length() < 60.0);
        near.map(|q| [q.x, q.y].map(f32::to_bits))
            .collect::<HashSet<_>>()
            .len()
    };
    let busiest = riders.iter().copied().max_by_key(crowd);
    let hub = || lattice().find_map(|p| sim.rail(p).nodes.iter().find(|n| n.hub).map(|n| n.pos));
    busiest.or_else(hub)
}

/// Where the track of a link starts and ends, clear of the structures at
/// its ends, or `None` if they stand so close that there is none.
fn ends(l: &FrameLink) -> Option<(sim::Vec2, sim::Vec2)> {
    let d = l.b.pos - l.a.pos;
    let len = d.length();
    if len < 1.0 {
        return None;
    }
    let dir = d * (1.0 / len);
    // From the centre of a square to its edge, less a small overlap.
    let trim = |n: &FrameNode| {
        if n.edge {
            n.half / dir.x.abs().max(dir.y.abs()) - 0.5
        } else {
            0.0
        }
    };
    let (from, to) = (trim(&l.a), len - trim(&l.b));
    // Platforms that touch leave only the two overlaps.
    (to - from > 1.5).then(|| (l.a.pos + dir * from, l.a.pos + dir * to))
}

/// One piece of track.
#[derive(Clone, Copy, Debug)]
struct Piece {
    /// The point its middle stands on.
    at: Vec3,
    yaw: f32,
    pitch: f32,
    /// Whether it is [`SHORT_M`] long instead of [`PIECE_M`].
    short: bool,
}

/// The pieces of track along a link. Each starts where the one before it
/// ends, on a slope too, and the last is laid back from the end, over the
/// one before it.
fn pieces(l: &FrameLink, map: &Heightmap) -> Vec<Piece> {
    let Some((from, to)) = ends(l) else {
        return Vec::new();
    };
    let d = to - from;
    let len = d.length();
    let short = len < PIECE_M;
    let long = if short { SHORT_M } else { PIECE_M };
    let at = |m: f32| {
        let p = from + d * (m / len);
        to_world(p.extend(height(map, p, [&l.a, &l.b])))
    };
    // How far along the map a pitched piece reaches from `m`, the way of
    // `sign`: one step settles it on an even slope, and a few where it changes.
    let reach = |m: f32, sign: f32| {
        let mut flat = long;
        for _ in 0..8 {
            let slope = (at(m + sign * flat).y - at(m).y) / flat;
            flat = long / (1.0 + slope * slope).sqrt();
        }
        flat
    };
    let mut out = Vec::new();
    let mut lay = |a: f32, b: f32| {
        let (p, q) = (at(a), at(b));
        out.push(Piece {
            at: (p + q) * 0.5,
            yaw: d.y.atan2(d.x),
            pitch: (q.y - p.y).atan2(b - a),
            short,
        });
    };
    let mut m = 0.0;
    loop {
        let end = m + reach(m, 1.0);
        if end >= len {
            break;
        }
        lay(m, end);
        m = end;
    }
    lay(len - reach(len, -1.0), len);
    out
}

/// The batches of track and trains, as indices into `staged`.
struct RailBatches {
    linked: usize,
    linked_far: usize,
    linked_short: usize,
    cut: usize,
    cut_far: usize,
    cut_short: usize,
    engine: usize,
    wagon: usize,
    staged: Vec<Staged>,
}

impl RailBatches {
    fn new(models: &ModelAssets, batches: &mut InstanceBatches) -> Self {
        let mut staged = Vec::new();
        let mut add = |mesh: &Handle<Mesh>, radius: f32, reach: f32| {
            let live = BatchKind::Model { scorch: 0.0 };
            batches.batches.push(Batch::new(mesh.clone(), live));
            staged.push(Staged {
                batch: batches.batches.len() - 1,
                radius: Some(radius),
                reach,
                instances: Vec::new(),
            });
            staged.len() - 1
        };
        let m = &models.rail;
        // Track is too low to throw a shadow worth its cost.
        let piece = 0.75 * PIECE_M;
        let tall = shadow_length(WAGON_M);
        Self {
            linked: add(&m.linked, piece, 0.0),
            linked_far: add(&m.linked_far, piece, 0.0),
            linked_short: add(&m.linked_short, piece, 0.0),
            cut: add(&m.cut, piece, 0.0),
            cut_far: add(&m.cut_far, piece, 0.0),
            cut_short: add(&m.cut_short, piece, 0.0),
            engine: add(&m.engine, TRAIN_RADIUS_M, tall),
            wagon: add(&m.wagon, TRAIN_RADIUS_M, tall),
            staged,
        }
    }
}

/// How the rail is drawn.
#[derive(Resource, Default)]
pub struct RailViews {
    batches: Option<RailBatches>,
    /// Every piece of track, whether it is linked, and whether it is
    /// short.
    track: Vec<(Instance, bool, bool)>,
    /// What `track` was laid for.
    laid: Option<(u32, u32)>,
    /// What the batches were filled for.
    strategic: bool,
    eye: Vec3,
    /// Whether the staged instances changed since they were last culled.
    changed: bool,
}

/// Lays the track again when the network has changed, and refills the
/// batches after each tick and when the detail level may have changed.
fn fill(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    camera: Single<&Transform, With<Camera3d>>,
    models: Res<ModelAssets>,
    mut views: ResMut<RailViews>,
    mut batches: ResMut<InstanceBatches>,
) {
    let Some(map) = &frame.heightmap else {
        return;
    };
    let views = &mut *views;
    let rail = &frame.rail;
    if rail.links.is_empty() && rail.riders.is_empty() && views.batches.is_none() {
        // A match without Lattice pays nothing.
        return;
    }
    let index = views
        .batches
        .get_or_insert_with(|| RailBatches::new(&models, &mut batches));
    let strategic = rts.is_strategic();
    let eye = camera.translation;
    let moved = !strategic && eye.distance_squared(views.eye) > REFILL_MOVE_M * REFILL_MOVE_M;
    let key = Some((frame.resets, rail.version));
    let relaid = views.laid != key;
    if relaid {
        views.laid = key;
        views.track.clear();
        for l in &rail.links {
            for p in pieces(l, map) {
                let lean = Attitude {
                    roll: 0.0,
                    pitch: p.pitch,
                };
                let piece = Instance::body(p.at, p.yaw, p.at, p.yaw, u32::from(l.owner));
                views
                    .track
                    .push((piece.tilted(lean, lean), l.linked, p.short));
            }
        }
    }
    if relaid || moved || strategic != views.strategic {
        views.strategic = strategic;
        views.eye = eye;
        views.changed = true;
        for k in [
            index.linked,
            index.linked_far,
            index.linked_short,
            index.cut,
            index.cut_far,
            index.cut_short,
        ] {
            index.staged[k].instances.clear();
        }
        for (piece, linked, short) in views.track.iter().filter(|_| !strategic) {
            let far = eye.distance_squared(piece.cur) > TRACK_FAR_M * TRACK_FAR_M;
            let k = match (*linked, *short, far) {
                (true, true, _) => index.linked_short,
                (true, false, false) => index.linked,
                (true, false, true) => index.linked_far,
                (false, true, _) => index.cut_short,
                (false, false, false) => index.cut,
                (false, false, true) => index.cut_far,
            };
            index.staged[k].instances.push(*piece);
        }
    }
    if frame.is_changed() || views.changed {
        views.changed = true;
        for k in [index.engine, index.wagon] {
            index.staged[k].instances.clear();
        }
        for r in rail.riders.iter().filter(|_| !strategic) {
            let k = if r.first { index.engine } else { index.wagon };
            let lean = |pitch| Attitude { roll: 0.0, pitch };
            let body = Instance::body(r.prev, r.prev_yaw, r.cur, r.yaw, u32::from(r.owner));
            index.staged[k]
                .instances
                .push(body.tilted(lean(r.prev_pitch), lean(r.pitch)));
        }
    }
}

/// Copies the track and trains in view into their batches.
fn cull_rail(
    camera: Single<(Ref<Frustum>, &GlobalTransform), With<Camera3d>>,
    depths: Res<CascadeDepths>,
    mut views: ResMut<RailViews>,
    mut batches: ResMut<InstanceBatches>,
) {
    let (frustum, eye) = &*camera;
    let views = &mut *views;
    let Some(index) = &views.batches else {
        return;
    };
    if views.changed || frustum.is_changed() {
        views.changed = false;
        cull(&index.staged, frustum, eye, &depths, &mut batches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(x: f32, y: f32, half: f32, edge: bool) -> FrameNode {
        FrameNode {
            pos: sim::Vec2::new(x, y),
            base: 0.0,
            half,
            edge,
        }
    }

    fn link(a: FrameNode, b: FrameNode) -> FrameLink {
        FrameLink {
            a,
            b,
            owner: 0,
            linked: true,
        }
    }

    /// The two ends of a piece, as the shader places them.
    fn span(p: &Piece) -> (Vec3, Vec3) {
        let long = if p.short { SHORT_M } else { PIECE_M };
        let turn = Quat::from_rotation_y(p.yaw) * Quat::from_rotation_z(p.pitch);
        let half = turn * Vec3::X * long * 0.5;
        (p.at - half, p.at + half)
    }

    #[test]
    fn track_covers_a_link_from_edge_to_edge_without_gaps() {
        let hills = sim::generate_skirmish_map(3, 201, 2).0;
        // Ridges and valleys at a slope of 0.45, near the steepest that
        // land units and track cross.
        let ridge = |i: u32| {
            let along = (i % 201 % 40) as f32;
            (along.min(40.0 - along) * 10.0 * 0.45 * 64.0) as u16
        };
        let ridges = Heightmap::from_raw(201, 201, (0..201 * 201).map(ridge).collect());
        let mut steepest = 0.0_f32;
        for map in [Heightmap::flat(201, 201), hills, ridges] {
            for k in 0..200 {
                // Links of 32 to 200 m, all over the map and at every angle.
                let a = k as f32 * 2.4;
                let mid = 1_000.0 + 3.5 * k as f32 * a.sin();
                let long = 32.0 + 0.84 * k as f32;
                let mut hub = node(mid, mid, 15.0, true);
                let (x, y) = (mid + long * a.cos(), mid + long * a.sin());
                let mut junction = node(x, y, 5.0, false);
                hub.base = map.sample(hub.pos) + 2.0;
                junction.base = map.sample(junction.pos) + 1.0;
                let l = link(hub, junction);
                let (from, to) = ends(&l).unwrap();
                let world = |p: sim::Vec2| to_world(p.extend(height(&map, p, [&l.a, &l.b])));
                let laid = pieces(&l, &map);
                let off = span(&laid[0]).0.distance(world(from));
                assert!(off < 0.1, "link {k}: starts {off} m off");
                let off = span(laid.last().unwrap()).1.distance(world(to));
                assert!(off < 0.1, "link {k}: ends {off} m off");
                for w in laid.windows(2) {
                    steepest = steepest.max(w[0].pitch.abs());
                    // The next starts at the end of the last, or before it.
                    let along = (to_world(to.extend(0.0)) - to_world(from.extend(0.0))).normalize();
                    let gap = (span(&w[1]).0 - span(&w[0]).1).dot(along);
                    assert!(gap < 0.1, "link {k}: a gap of {gap} m");
                }
            }
        }
        assert!(steepest > 0.4, "no steep slope tested: {steepest}");
    }

    #[test]
    fn short_links_stay_between_their_structures() {
        let map = Heightmap::flat(101, 101);
        let l = link(
            node(400.0, 400.0, 15.0, true),
            node(429.0, 400.0, 10.0, true),
        );
        let laid = pieces(&l, &map);
        assert!(!laid.is_empty());
        for p in &laid {
            let (a, b) = span(p);
            assert!(a.x > 414.4 && b.x < 419.6, "{a} to {b}");
        }
    }

    #[test]
    fn track_leaves_a_platform_level_at_every_angle() {
        let map = Heightmap::flat(101, 101);
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::TAU / 16.0;
            let mut hub = node(400.0, 400.0, 15.0, true);
            hub.base = map.sample(hub.pos) + 3.0;
            let l = link(
                hub,
                node(400.0 + 150.0 * a.cos(), 400.0 + 150.0 * a.sin(), 5.0, false),
            );
            let (from, _) = ends(&l).unwrap();
            assert!((height(&map, from, [&hub]) - hub.base).abs() < 0.01);
        }
    }

    #[test]
    fn structures_that_touch_have_no_track_between_them() {
        let l = link(node(0.0, 0.0, 15.0, true), node(25.0, 0.0, 10.0, true));
        assert!(pieces(&l, &Heightmap::flat(11, 11)).is_empty());
    }

    #[test]
    fn track_climbs_to_the_base_of_a_node() {
        let map = Heightmap::flat(101, 101);
        let ground = map.sample(sim::Vec2::new(500.0, 500.0));
        let mut n = node(500.0, 500.0, 5.0, false);
        n.base = ground + 3.0;
        let at = |x: f32| height(&map, sim::Vec2::new(500.0 + x, 500.0), [&n]) - ground;
        assert!((at(0.0) - 3.0).abs() < 1e-4);
        assert!((at(5.0) - 3.0).abs() < 1e-4);
        assert!((at(5.0 + RAMP_M * 0.5) - 1.5).abs() < 1e-3);
        assert!(at(5.0 + RAMP_M).abs() < 1e-4);
    }

    /// Runs a match until Lattice's AI rides its rails, and checks what the
    /// snapshot holds of it.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn riders_run_on_the_track_of_their_owner() {
        let mut game = lattice_match();
        let mut rail = FrameRail::default();
        let mut moving = 0;
        while moving < 50 {
            assert!(game.sim.current_tick() < 18_000, "nobody rode a train");
            game.step();
            rail.take(&game.sim, Viewpoint(None));
            for r in &rail.riders {
                // 5 m a tick, and up or down with the ground.
                let flat = Vec2::new(r.cur.x - r.prev.x, r.cur.z - r.prev.z);
                assert!(flat.length() < 5.01, "a rider jumped {} m", flat.length());
                moving += usize::from(flat.length() > 1.0);
                assert!(rail.links.iter().any(|l| l.owner == r.owner));
            }
        }
        // Each faces along its link, seen for the first time or not, and
        // reading a tick again moves none.
        let mut fresh = FrameRail::default();
        fresh.take(&game.sim, Viewpoint(None));
        let kept = rail.riders.clone();
        rail.take(&game.sim, Viewpoint(None));
        assert_eq!(rail.riders, kept);
        for (new, old) in fresh.riders.iter().zip(&kept) {
            assert_eq!((new.id, new.yaw, new.pitch), (old.id, old.yaw, old.pitch));
            let step = old.cur - old.prev;
            if step.length() > 1.0 && old.prev_yaw == old.yaw {
                let along = Quat::from_rotation_y(old.yaw) * Vec3::X;
                assert!(step.with_y(0.0).normalize().dot(along) > 0.99);
            }
        }
        // The other player has no rail and sees none of it.
        let mut other = FrameRail::default();
        other.take(&game.sim, Viewpoint(Some(1)));
        assert!(other.links.is_empty() && other.riders.is_empty());
        // The same network keeps its version, and so its track.
        let version = rail.version;
        rail.take(&game.sim, Viewpoint(None));
        assert_eq!(rail.version, version);
    }

    fn lattice_match() -> crate::Game {
        crate::Game::skirmish(&crate::Skirmish {
            ai: 2,
            difficulty: vec![ai::Difficulty::Hard, ai::Difficulty::Easy],
            factions: vec![Faction::Lattice, Faction::Brood],
            map_km: 10,
            spectate: true,
            seed: 3,
        })
    }
}
