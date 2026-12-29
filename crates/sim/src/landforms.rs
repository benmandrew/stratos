//! Terrain for skirmish maps: rolling ground, plateaus with ramps, curved
//! crags and soft hills, the same for every player.
//!
//! Every height is a sum over the map turned by each player's share of a
//! circle, and every landform has a copy for each player, so the ground
//! looks alike from every start.
//!
//! *Lanes* join each start to the centre and to the starts beside it. No
//! landform comes within [`LANE_HALF_M`] of a lane, and any two stand at
//! least [`BETWEEN_M`] apart, so an army always has a wide way through.
//!
//! - A **plateau** is high ground with cliffs round it and two or three
//!   ramps wide enough for a column.
//! - A **crag** is a curved wall with soft feet, too steep to cross. It is
//!   short, and round it the ground is open.
//! - A **hill** is soft all over: land units drive across it.

use rayon::prelude::*;

use crate::heightmap::{Heightmap, METRES_PER_UNIT, Octave, SAMPLE_SPACING_M, smoothstep};
use crate::math::Vec2;
use crate::rng::{self, rand_f32};

/// Half the width of a lane kept clear of landforms.
pub const LANE_HALF_M: f32 = 170.0;
/// The least open ground between two landforms.
pub const BETWEEN_M: f32 = 200.0;
/// Landforms keep this far from a start.
const START_CLEAR_M: f32 = 750.0;

/// Relief of the rolling ground, as a share of the map's extent, up to
/// [`RELIEF_MAX_M`]. It alone stays well below the slope land units climb.
const RELIEF_PER_M: f32 = 0.022;
const RELIEF_MAX_M: f32 = 220.0;
/// The ground stays above this.
const FLOOR_M: f32 = 20.0;
/// Each octave's height, as a share of the one before it.
const FALLOFF: f32 = 0.45;
/// The shortest wavelength of the rolling ground.
const SHORTEST_M: f32 = 80.0;

/// Slope of a plateau's cliffs and of a crag's flanks at their steepest.
const CLIFF_SLOPE: f32 = 1.6;
/// Slope of a hill at its steepest.
const HILL_SLOPE: f32 = 0.16;
/// Slope of a ramp, which rolling ground adds to.
const RAMP_SLOPE: f32 = 0.2;
/// Half the width of a ramp's flat part, and the width of each side.
const RAMP_HALF_M: f32 = 90.0;
const RAMP_SIDE_M: f32 = 90.0;

/// One plateau, one crag and two hills are tried per this much ground.
const AREA_M2: f32 = 7.0e6;
/// Places tried for each landform before it is left out.
const TRIES: u32 = 24;

/// A turn about the map's centre.
#[derive(Clone, Copy)]
struct Turn {
    cos: f32,
    sin: f32,
}

impl Turn {
    /// The `k`th of `n` equal turns. Quarter turns are exact.
    fn nth(k: usize, n: usize) -> Self {
        let (cos, sin) = match (4 * k).checked_rem(n) {
            Some(0) => [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][(4 * k / n) % 4],
            _ => {
                let a = k as f32 * std::f32::consts::TAU / n as f32;
                (libm::cosf(a), libm::sinf(a))
            }
        };
        Self { cos, sin }
    }

    fn of(self, v: Vec2) -> Vec2 {
        Vec2::new(
            v.x * self.cos - v.y * self.sin,
            v.x * self.sin + v.y * self.cos,
        )
    }
}

enum Shape {
    Plateau {
        height: f32,
        /// Waves of the outline: share of the radius, and phase, of the
        /// second, third and fifth harmonics.
        waves: [(f32, f32); 3],
        /// Directions of the ramps.
        ramps: Vec<f32>,
    },
    Crag {
        height: f32,
        /// The spine is an arc of a circle of this radius.
        bend: f32,
        /// Direction from the landform's middle to the circle's centre.
        towards: f32,
        half_length: f32,
        half_width: f32,
    },
    Hill {
        height: f32,
        /// Direction of the long axis, and the short one's share of it.
        axis: f32,
        narrow: f32,
    },
}

/// A landform, placed relative to the map's centre.
struct Landform {
    at: Vec2,
    /// Beyond this distance it leaves the ground alone.
    reach: f32,
    shape: Shape,
}

impl Landform {
    /// How far the ground rises at `p`, relative to the map's centre.
    fn rise(&self, p: Vec2) -> f32 {
        let d = p - self.at;
        let dist_sq = d.length_squared();
        if dist_sq >= self.reach * self.reach {
            return 0.0;
        }
        let dist = dist_sq.sqrt();
        match &self.shape {
            Shape::Hill {
                height,
                axis,
                narrow,
            } => {
                let (c, s) = (libm::cosf(*axis), libm::sinf(*axis));
                let q = Vec2::new(d.x * c + d.y * s, (d.y * c - d.x * s) / narrow);
                height * smoothstep((1.0 - q.length() / self.reach).max(0.0))
            }
            Shape::Plateau {
                height,
                waves,
                ramps,
            } => {
                let cliff = height / CLIFF_SLOPE * 1.5;
                let apron = height / RAMP_SLOPE * 1.5;
                // The outline sits inside the reach by the ramps' length.
                let mean = self.reach - apron;
                let angle = libm::atan2f(d.y, d.x);
                let mut rim = 1.0;
                for (k, (share, phase)) in [2.0, 3.0, 5.0].into_iter().zip(waves) {
                    rim -= share * (1.0 + libm::sinf(k * angle + phase)) * 0.5;
                }
                let rim = mean * rim;
                let past = dist - rim;
                let steep = smoothstep((1.0 - past / cliff).clamp(0.0, 1.0));
                let mut up = steep;
                for &r in ramps {
                    let (c, s) = (libm::cosf(r), libm::sinf(r));
                    let along = d.x * c + d.y * s;
                    if along <= 0.0 {
                        continue;
                    }
                    let across = (d.y * c - d.x * s).abs();
                    let side =
                        smoothstep((1.0 - (across - RAMP_HALF_M) / RAMP_SIDE_M).clamp(0.0, 1.0));
                    // The ramp falls evenly from the rim to the foot.
                    let even = (1.0 - past / (height / RAMP_SLOPE)).clamp(0.0, 1.0);
                    up = up.max(steep + (even - steep) * side);
                }
                height * up
            }
            Shape::Crag {
                height,
                bend,
                towards,
                half_length,
                half_width,
            } => {
                let to = Vec2::new(libm::cosf(*towards), libm::sinf(*towards));
                let from_hub = d - to * *bend;
                let across = (from_hub.length() - bend).abs();
                // The angle off the middle of the arc, times the radius.
                let side = to.x * from_hub.y - to.y * from_hub.x;
                let along = libm::atan2f(side.abs(), -from_hub.dot(to)) * bend;
                let taper = 250.0f32.min(*half_length);
                let end = smoothstep(((half_length - along) / taper).clamp(0.0, 1.0));
                height * end * smoothstep((1.0 - across / half_width).clamp(0.0, 1.0))
            }
        }
    }
}

/// Distance from `p` to the segment from `a` to `b`.
fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// The lanes as segments, relative to the map's centre: from each start
/// to the centre, and along an arc to the next start. Two players' arcs
/// are flattened, so that a flank march is not half a circle.
fn lanes(first: Vec2, players: usize) -> Vec<(Vec2, Vec2)> {
    const PIECES: usize = 12;
    let out = first.length();
    let u = first / out.max(1e-3);
    let v = Vec2::new(-u.y, u.x) * if players == 2 { 0.6 } else { 1.0 };
    let arc = std::f32::consts::TAU / players as f32;
    let mut segments = Vec::new();
    for k in 0..players {
        let turn = Turn::nth(k, players);
        segments.push((turn.of(first), Vec2::ZERO));
        let point = |i: usize| {
            let a = arc * i as f32 / PIECES as f32;
            turn.of((u * libm::cosf(a) + v * libm::sinf(a)) * out)
        };
        segments.extend((0..PIECES).map(|i| (point(i), point(i + 1))));
    }
    segments
}

/// Places the landforms: each try for one player's share is copied for the
/// others, and kept only if every copy has room.
fn place(seed: u64, side: f32, first: Vec2, players: usize, deposits: &[Vec2]) -> Vec<Landform> {
    let lanes = lanes(first, players);
    let turns: Vec<Turn> = (0..players).map(|k| Turn::nth(k, players)).collect();
    let share = side * side / players as f32;
    let count = (share / AREA_M2 + 0.5) as u32;
    // Small maps get small landforms.
    let scale = (side / 8_000.0).clamp(0.3, 1.0);
    let mut kept: Vec<Landform> = Vec::new();
    for k in 0..4 * count {
        // The first tries are the plateaus, which need the most room.
        let kind = k / count;
        let r = |t: u32, j: u32| {
            let entity = u64::from(k) << 16 | u64::from(t);
            rand_f32(seed, j, entity, rng::stream::TERRAIN_RIDGE)
        };
        let height = match kind {
            0 => (45.0 + 35.0 * r(0, 0)) * scale,
            1 => (55.0 + 45.0 * r(0, 0)) * scale,
            _ => (20.0 + 35.0 * r(0, 0)) * scale,
        };
        let (reach, body, shape) = match kind {
            0 => {
                let body = (420.0 + 600.0 * r(0, 1)) * scale;
                let n = 2 + (r(0, 2) * 2.0) as usize;
                let turn = r(0, 3) * std::f32::consts::TAU;
                let ramps = (0..n)
                    .map(|i| {
                        let even = i as f32 / n as f32 * std::f32::consts::TAU;
                        turn + even + (r(0, 4 + i as u32) - 0.5) * 0.8
                    })
                    .collect();
                let waves = [0.26, 0.2, 0.12]
                    .into_iter()
                    .enumerate()
                    .map(|(i, w)| (w, r(0, 8 + i as u32) * std::f32::consts::TAU))
                    .collect::<Vec<_>>();
                let shape = Shape::Plateau {
                    height,
                    waves: [waves[0], waves[1], waves[2]],
                    ramps,
                };
                let reach = body + height / RAMP_SLOPE * 1.5;
                (reach, body + height / CLIFF_SLOPE * 1.5, shape)
            }
            1 => {
                let half_length = (350.0 + 400.0 * r(0, 1)) * scale;
                let half_width = height / CLIFF_SLOPE * 1.5;
                let shape = Shape::Crag {
                    height,
                    bend: half_length * (0.9 + 1.2 * r(0, 2)),
                    towards: r(0, 3) * std::f32::consts::TAU,
                    half_length,
                    half_width,
                };
                let reach = half_length + half_width;
                (reach, reach, shape)
            }
            _ => {
                // The steepest slope of a smoothstep is 1.5 over its width.
                let narrow = 0.4 + 0.5 * r(0, 1);
                let shape = Shape::Hill {
                    height,
                    axis: r(0, 2) * std::f32::consts::TAU,
                    narrow,
                };
                (height * 1.5 / (HILL_SLOPE * narrow), 0.0, shape)
            }
        };
        let hill = matches!(shape, Shape::Hill { .. });
        let mut form = Landform {
            at: Vec2::ZERO,
            reach,
            shape,
        };
        for t in 1..=TRIES {
            let at = Vec2::new(r(t, 0) - 0.5, r(t, 1) - 0.5) * side;
            let edge = 0.5 * side - at.x.abs().max(at.y.abs());
            let copies: Vec<Vec2> = turns.iter().map(|t| t.of(at)).collect();
            let apart = |min: f32| copies[1..].iter().all(|&c| (c - at).length() > min);
            let clear = if hill {
                // Hills only keep off the cliffs, so that no ramp or lane
                // becomes too steep where they add up.
                kept.iter()
                    .all(|o| (o.at - at).length() > 0.8 * (o.reach + reach))
                    && turns.iter().all(|t| (t.of(first) - at).length() > reach)
                    && apart(2.0 * reach)
            } else {
                edge > body + 100.0
                    && turns
                        .iter()
                        .all(|t| (t.of(first) - at).length() > START_CLEAR_M * scale + body)
                    && lanes
                        .iter()
                        .all(|&(a, b)| segment_distance(at, a, b) > LANE_HALF_M + body)
                    && deposits.iter().all(|&d| {
                        let away = (d - at).length();
                        // On the flat top, or well off the foot.
                        away > reach + 60.0 || (kind == 0 && away < 0.25 * body)
                    })
                    && kept
                        .iter()
                        .all(|o| (o.at - at).length() > o.reach + reach + BETWEEN_M * scale)
                    && apart(2.0 * reach + BETWEEN_M * scale)
            };
            if clear {
                form.at = at;
                for (turn, &c) in turns.iter().zip(&copies) {
                    kept.push(turned(&form, *turn, c));
                }
                break;
            }
        }
    }
    kept
}

/// The copy of a landform under a turn, standing at `at`.
fn turned(f: &Landform, turn: Turn, at: Vec2) -> Landform {
    let by = libm::atan2f(turn.sin, turn.cos);
    let shape = match &f.shape {
        Shape::Hill {
            height,
            axis,
            narrow,
        } => Shape::Hill {
            height: *height,
            axis: axis + by,
            narrow: *narrow,
        },
        Shape::Plateau {
            height,
            waves,
            ramps,
        } => Shape::Plateau {
            height: *height,
            waves: std::array::from_fn(|i| {
                let k = [2.0, 3.0, 5.0][i];
                (waves[i].0, waves[i].1 - k * by)
            }),
            ramps: ramps.iter().map(|r| r + by).collect(),
        },
        Shape::Crag {
            height,
            bend,
            towards,
            half_length,
            half_width,
        } => Shape::Crag {
            height: *height,
            bend: *bend,
            towards: towards + by,
            half_length: *half_length,
            half_width: *half_width,
        },
    };
    Landform {
        at,
        reach: f.reach,
        shape,
    }
}

/// Generates a square map's ground: `samples` a side, with the first of
/// `players` starts at `first`. Every random value comes from the counter-
/// based generator, so it depends only on the arguments.
pub fn generate(
    seed: u64,
    samples: u32,
    first: Vec2,
    players: usize,
    deposits: &[Vec2],
) -> Heightmap {
    let side = (samples - 1) as f32 * SAMPLE_SPACING_M;
    let centre = Vec2::new(side, side) * 0.5;
    let relative: Vec<Vec2> = deposits.iter().map(|&d| d - centre).collect();
    let forms = place(seed, side, first - centre, players, &relative);
    let turns: Vec<Turn> = (0..players).map(|k| Turn::nth(k, players)).collect();

    // The noise lattice covers the map's corners under every turn.
    let span = side * std::f32::consts::SQRT_2 + 2.0;
    let mid = Vec2::new(span, span) * 0.5;
    let mut wavelength = 5_120.0f32;
    while wavelength > 2.0 * SHORTEST_M && wavelength > side * 0.5 {
        wavelength *= 0.5;
    }
    let mut octaves = Vec::new();
    let (mut amplitude, mut total) = (1.0f32, 0.0f32);
    while wavelength >= SHORTEST_M {
        let index = octaves.len() as u64;
        octaves.push(Octave::new(seed, index, wavelength, amplitude, span));
        total += amplitude;
        amplitude *= FALLOFF;
        wavelength *= 0.5;
    }
    // Averaging copies flattens the ground; the root makes up for it.
    let relief = (side * RELIEF_PER_M).min(RELIEF_MAX_M);
    let scale = relief / total / (players as f32).sqrt();
    // Half the relief, whatever the number of players.
    let level = 0.5 * relief * (1.0 - (players as f32).sqrt());

    // A half turn, or a quarter turn if every fourth player's share is one,
    // puts samples on samples, so only the rest of the turns need working
    // out: the others are copies.
    let n = samples as usize;
    let half = n.div_ceil(2);
    let (rows, cols) = match players {
        p if p.is_multiple_of(4) => (half, half),
        p if p.is_multiple_of(2) => (half, n),
        _ => (n, n),
    };
    let mut part = vec![0u16; rows * cols];
    part.par_chunks_mut(cols)
        .enumerate()
        .for_each(|(row, out)| {
            let y = row as f32 * SAMPLE_SPACING_M - centre.y;
            let near: Vec<&Landform> = (forms.iter())
                .filter(|f| (f.at.y - y).abs() < f.reach)
                .collect();
            for (col, h) in out.iter_mut().enumerate() {
                let p = Vec2::new(col as f32 * SAMPLE_SPACING_M - centre.x, y);
                let mut m = 0.0f32;
                for t in &turns {
                    let q = t.of(p) + mid;
                    for o in &octaves {
                        m += o.sample(q.x, q.y);
                    }
                }
                m = m * scale + level;
                for f in &near {
                    m += f.rise(p);
                }
                *h = ((m + FLOOR_M).max(0.0) / METRES_PER_UNIT + 0.5).min(f32::from(u16::MAX))
                    as u16;
            }
        });
    if (rows, cols) == (n, n) {
        return Heightmap::from_raw(samples, samples, part);
    }
    let mut heights = vec![0u16; n * n];
    heights.par_chunks_mut(n).enumerate().for_each(|(y, out)| {
        for (x, h) in out.iter_mut().enumerate() {
            let (mut x, mut y) = (x, y);
            while x >= cols || y >= rows {
                (x, y) = if cols < n {
                    (n - 1 - y, x)
                } else {
                    (n - 1 - x, n - 1 - y)
                };
            }
            *h = part[y * cols + x];
        }
    });
    Heightmap::from_raw(samples, samples, heights)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::generate_skirmish_map;
    use crate::nav::{MAX_CLEARANCE, NavGrid};

    /// The ground looks the same from every start, to within a metre: a
    /// turn's rounding and the bases' and deposits' snapping to cells move
    /// it a little.
    #[test]
    fn the_ground_is_the_same_for_every_player() {
        for players in [2, 4, 8] {
            let (map, _) = generate_skirmish_map(5, 601, players);
            let mid = map.extent() * 0.5;
            let turn = Turn::nth(if players == 8 { 2 } else { 1 }, players);
            for row in (0..=600).step_by(20) {
                for col in (0..=600).step_by(20) {
                    let d = Vec2::new(col as f32, row as f32) * SAMPLE_SPACING_M - mid;
                    let (a, b) = (map.sample(mid + d), map.sample(mid + turn.of(d)));
                    assert!((a - b).abs() < 1.0, "{players} players, {d:?}: {a} and {b}");
                }
            }
        }
    }

    /// The widest units can walk every lane, 150 m either side of its
    /// middle, and reach every start and deposit.
    #[test]
    fn lanes_are_wide_and_everything_is_joined() {
        for (seed, players) in [(1, 2), (2, 2), (3, 3), (4, 4), (6, 2)] {
            let (map, info) = generate_skirmish_map(seed, 801, players);
            let nav = NavGrid::new(&map);
            let mid = map.extent() * 0.5;
            let component = |p: Vec2| nav.component(nav.cell_at(p), MAX_CLEARANCE);
            let home = component(info.starts[0]);
            assert!(home.is_some());
            for (a, b) in lanes(info.starts[0] - mid, players) {
                let along = b - a;
                let side = Vec2::new(-along.y, along.x) / along.length();
                for i in 0..=20 {
                    for off in [-150.0, -75.0, 0.0, 75.0, 150.0] {
                        let p = mid + a + along * (i as f32 / 20.0) + side * off;
                        assert_eq!(component(p), home, "seed {seed}: the lane at {p:?}");
                    }
                }
            }
            for &p in info.starts.iter().chain(&info.deposits) {
                assert_eq!(component(p), home, "seed {seed}: {p:?}");
            }
        }
    }

    /// There is high ground to use: steep cells, and few of them.
    #[test]
    fn maps_have_cliffs_but_stay_open() {
        for seed in 1..=4 {
            let (map, _) = generate_skirmish_map(seed, 1_001, 2);
            let nav = NavGrid::new(&map);
            let cells = nav.cols() * nav.rows();
            let steep = (0..cells).filter(|&c| nav.is_blocked(c)).count() as f32;
            let share = steep / cells as f32;
            assert!((0.005..0.05).contains(&share), "seed {seed}: {share}");
        }
    }
}
