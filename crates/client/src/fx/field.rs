//! What a battle leaves on the field: the tracks of its vehicles, the dust
//! behind its columns, fires and tall columns of smoke over its wrecks,
//! and debris thrown from what blows up.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use super::Rng;
use super::particles::{Particle, Particles};

/// A vehicle lays a length of track marks each time it has gone this far,
/// in metres.
const MARK_M: f32 = 6.0;
/// Further than this between two ticks is a jump, which leaves no marks.
const JUMP_M: f32 = 25.0;
/// Seconds track marks take to fade.
pub const MARK_SECS: f32 = 45.0;
/// Free fall for debris, in m/s²: a little faster than the real thing, so
/// that it looks heavy from high up.
const DEBRIS_FALL: f32 = 14.0;
/// The drift of smoke columns, one wind for the whole map.
const WIND: Vec3 = Vec3::new(2.2, 0.0, 0.9);
/// Seconds a puff of a smoke column lasts.
const COLUMN_PUFF_SECS: f32 = 18.0;
/// Chance per tick that a column sends up a puff.
const COLUMN_CHANCE: f32 = 0.2;
/// Columns that smoke at once at most.
pub const MAX_COLUMNS: usize = 40;
/// Metres between smoke columns at least.
const COLUMN_GAP_M: f32 = 45.0;

/// Where each vehicle's track marks end, by unit ID.
#[derive(Debug, Default)]
pub struct Tracks {
    ends: HashMap<u64, Vec3>,
    next: HashMap<u64, Vec3>,
}

impl Tracks {
    pub fn clear(&mut self) {
        self.ends.clear();
    }

    /// Starts a tick. Vehicles not given to [`Tracks::roll`] before
    /// [`Tracks::end`] are forgotten.
    pub fn begin(&mut self) {
        self.next.clear();
    }

    /// Vehicle `id` stands at `at`, on ground of unit normal `normal`. If
    /// it has gone far enough, returns the mark it leaves: `half` metres
    /// from its centre to the outer edge of a track.
    pub fn roll(
        &mut self,
        id: u64,
        at: Vec3,
        half: f32,
        normal: impl FnOnce(Vec3) -> Vec3,
        now: f32,
    ) -> Option<Particle> {
        let last = self.ends.get(&id).copied().unwrap_or(at);
        let d = at.distance(last);
        if d < MARK_M {
            self.next.insert(id, last);
            return None;
        }
        self.next.insert(id, at);
        let mid = (last + at) * 0.5;
        (d < JUMP_M).then(|| mark(last, at, half, normal(mid), now))
    }

    pub fn end(&mut self) {
        std::mem::swap(&mut self.ends, &mut self.next);
    }
}

/// Two bands of tread marks on the ground from `from` to `to`.
fn mark(from: Vec3, to: Vec3, half: f32, normal: Vec3, now: f32) -> Particle {
    let along = to - from;
    // A little over its length, so that marks meet in turns.
    let long = (along.length() * 0.5 + 0.2 * half) / half;
    Particle {
        pos: (from + to) * 0.5,
        born: now,
        life: MARK_SECS,
        size: [half, half],
        colour: [
            LinearRgba::new(0.045, 0.036, 0.025, 0.42),
            LinearRgba::new(0.045, 0.036, 0.025, 0.0),
        ],
        stretch: along.normalize_or_zero() * long,
        ground: normal,
        ..default()
    }
}

/// Dust from a land unit of radius `radius` at `at` that moves with
/// velocity `vel`.
pub fn dust_puff(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, vel: Vec3, radius: f32) {
    let back = -vel.normalize_or_zero();
    let side = Vec3::new(rng.signed(), 0.0, rng.signed()) * radius * 0.5;
    let shade = 0.9 + 0.2 * rng.f();
    fx.smoke.push(Particle {
        pos: at + back * radius * 0.8 + side + Vec3::Y * radius * 0.15,
        vel: vel * 0.15 + WIND * 0.4 + Vec3::Y * (0.8 + 0.6 * rng.f()),
        drag: 0.4,
        born: now + rng.f() * sim::TICK_SECONDS,
        life: 3.2 + 1.6 * rng.f(),
        size: [radius * 0.45, radius * 2.0],
        colour: [
            LinearRgba::new(0.3 * shade, 0.26 * shade, 0.18 * shade, 0.27),
            LinearRgba::new(0.36, 0.33, 0.25, 0.0),
        ],
        fade_in: 0.12,
        spin: rng.angle(),
        ..default()
    });
}

/// A lick of flame on a hull of radius `radius` at `at`.
pub fn flame(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, radius: f32) {
    fx.glow.push(Particle {
        pos: at + Vec3::new(rng.signed(), 1.0, rng.signed()) * radius * 0.35,
        vel: Vec3::Y * (2.0 + 0.5 * radius),
        born: now + rng.f() * sim::TICK_SECONDS,
        life: 0.45 + 0.2 * rng.f(),
        size: [radius * 0.4, radius * 0.2],
        colour: [
            LinearRgba::new(2.6, 0.95, 0.16, 0.95),
            LinearRgba::new(0.6, 0.1, 0.0, 0.0),
        ],
        stretch: Vec3::Y * 1.7,
        ..default()
    });
}

/// Pieces of a hull of radius `radius` that blows up at `at`: dark chunks
/// thrown out that fall back to the ground, some of them burning.
pub fn debris(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, radius: f32) {
    let n = (3.0 + radius * 0.5).min(12.0) as usize;
    for k in 0..n {
        let a = rng.angle();
        let out = (2.0 + 1.6 * radius.sqrt()) * (0.5 + rng.f());
        let up = (6.0 + 2.5 * radius.sqrt()) * (0.6 + 0.6 * rng.f());
        let vel = Vec3::new(a.cos() * out, up, a.sin() * out);
        // It is gone once it is back at the height it left.
        let life = 2.0 * up / DEBRIS_FALL;
        let size = (0.11 * radius).clamp(0.3, 1.8) * (0.6 + 0.8 * rng.f());
        let dark = LinearRgba::new(0.03, 0.028, 0.026, 1.0);
        let chunk = Particle {
            pos: at,
            vel,
            fall: DEBRIS_FALL,
            born: now,
            life,
            size: [size, size],
            colour: [dark, dark],
            spin: rng.angle(),
            stretch: Vec3::new(rng.signed(), rng.signed(), rng.signed()).normalize_or(Vec3::X)
                * 1.6,
            ..default()
        };
        fx.smoke.push(chunk);
        if k % 3 == 0 {
            fx.glow.push(Particle {
                size: [size * 1.3, size * 0.5],
                colour: [
                    LinearRgba::new(1.0, 0.55, 0.15, 0.9),
                    LinearRgba::new(0.8, 0.15, 0.0, 0.0),
                ],
                stretch: Vec3::ZERO,
                ..chunk
            });
        }
    }
}

/// A tall column of smoke over a large wreck, there to be seen from far
/// out.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub pos: Vec3,
    pub radius: f32,
    born: f32,
    life: f32,
}

impl Column {
    /// The column over a wreck of radius `radius` at `pos`.
    pub fn new(pos: Vec3, radius: f32, now: f32) -> Self {
        Self {
            pos,
            radius,
            born: now,
            life: (40.0 + 3.0 * radius).min(100.0),
        }
    }

    pub fn alive(&self, now: f32) -> bool {
        now - self.born < self.life
    }

    /// Whether another column at `pos` would stand too near this one.
    pub fn crowds(&self, pos: Vec3) -> bool {
        self.pos.distance_squared(pos) < COLUMN_GAP_M * COLUMN_GAP_M
    }

    /// One tick of it: now and then, a dark puff that climbs and drifts
    /// with the wind as it spreads. The column thins out over its last
    /// third.
    pub fn smoke(&self, fx: &mut Particles, rng: &mut Rng, now: f32) {
        if rng.f() > COLUMN_CHANCE {
            return;
        }
        let left = (3.0 * (1.0 - (now - self.born) / self.life)).clamp(0.0, 1.0);
        let r = self.radius.clamp(5.0, 22.0);
        let jitter = Vec3::new(rng.signed(), 0.0, rng.signed());
        // Puffs of different greys, so that the column looks lumpy.
        let grey = 0.012 + 0.05 * rng.f();
        fx.columns.push(Particle {
            pos: self.pos + jitter * r * 0.35 + Vec3::Y * r * 0.3,
            vel: Vec3::Y * (4.5 + 1.2 * rng.f()) + WIND + jitter * 0.4,
            born: now,
            life: COLUMN_PUFF_SECS * (0.85 + 0.3 * rng.f()),
            size: [r * 0.4, r * 1.5],
            colour: [
                LinearRgba::new(grey, grey * 0.95, grey * 0.9, 0.85 * left),
                LinearRgba::new(grey + 0.12, grey + 0.12, grey + 0.13, 0.0),
            ],
            fade_in: 0.05,
            spin: rng.angle(),
            ..default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::particles::{MAX_COLUMN_PUFFS, MAX_SMOKE};
    use super::*;

    fn up(_: Vec3) -> Vec3 {
        Vec3::Y
    }

    /// Lays the marks of one vehicle along `path`.
    fn drive(path: impl IntoIterator<Item = Vec3>) -> Vec<Particle> {
        let mut tracks = Tracks::default();
        let mut laid = Vec::new();
        for p in path {
            tracks.begin();
            laid.extend(tracks.roll(7, p, 2.0, up, 0.0));
            tracks.end();
        }
        laid
    }

    #[test]
    fn marks_cover_the_way_a_vehicle_went() {
        let laid = drive((0..=100).map(|k| Vec3::X * k as f32));
        assert!((14..=17).contains(&laid.len()), "{} marks", laid.len());
        // Each begins where the one before it ends, or a little sooner.
        for w in laid.windows(2) {
            let half = |p: &Particle| p.stretch.length() * p.size[0];
            let gap = w[1].pos.x - half(&w[1]) - (w[0].pos.x + half(&w[0]));
            assert!((-1.0..=0.0).contains(&gap), "a gap of {gap} m");
        }
        assert!(laid.iter().all(|p| p.ground == Vec3::Y));
    }

    #[test]
    fn jumps_and_standing_still_leave_no_marks() {
        assert!(drive([Vec3::ZERO; 50]).is_empty());
        assert!(drive([Vec3::ZERO, Vec3::X * 500.0]).is_empty());
    }

    #[test]
    fn a_vehicle_out_of_view_is_forgotten() {
        let mut tracks = Tracks::default();
        tracks.begin();
        tracks.roll(7, Vec3::ZERO, 2.0, up, 0.0);
        tracks.end();
        tracks.begin();
        tracks.end();
        tracks.begin();
        assert!(tracks.roll(7, Vec3::X * 10.0, 2.0, up, 0.0).is_none());
    }

    #[test]
    fn debris_falls_back_to_where_it_left() {
        let mut fx = Particles::default();
        debris(&mut fx, &mut Rng(3), 0.0, Vec3::Y * 5.0, 8.0);
        assert!(fx.smoke.len() >= 5 && !fx.glow.is_empty());
        for p in fx.smoke.iter() {
            let y = |t: f32| p.at(t).y;
            assert!(y(p.life * 0.5) > 6.0, "it goes up");
            assert!((y(p.life) - 5.0).abs() < 1e-2, "ends at {}", y(p.life));
        }
    }

    #[test]
    fn the_most_columns_fit_their_pool() {
        let mut fx = Particles::default();
        let mut rng = Rng(11);
        let columns: Vec<Column> = (0..MAX_COLUMNS)
            .map(|k| Column::new(Vec3::X * 100.0 * k as f32, 20.0, 0.0))
            .collect();
        let mut most = 0;
        for k in 0..400 {
            let now = k as f32 * sim::TICK_SECONDS;
            for c in columns.iter().filter(|c| c.alive(now)) {
                c.smoke(&mut fx, &mut rng, now);
            }
            fx.columns.retain(|p| p.alive(now));
            most = most.max(fx.columns.len());
        }
        assert!(most > MAX_COLUMN_PUFFS / 2, "{most} puffs");
        assert!(most < MAX_COLUMN_PUFFS, "{most} puffs");
        assert!(fx.smoke.is_empty() && MAX_SMOKE > 0);
        // It climbs high enough to be seen over a battle.
        let top = fx.columns.iter().map(|p| p.at(400.0 * sim::TICK_SECONDS).y);
        assert!(top.fold(0.0, f32::max) > 60.0);
    }
}
