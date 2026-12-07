//! Every sound the game plays, synthesised in code at start-up from
//! oscillators, noise, envelopes and filters, so the repository holds no
//! audio files. Synthesis is a pure function of the cue and variant: the
//! same inputs give the same samples on every run.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// Sample rate of the synthesised sounds. The mixer resamples to the
/// device's rate.
pub const RATE: u32 = 48_000;
/// Versions of each combat sound, with other noise and a slightly other
/// pitch, so repeats do not sound identical.
pub const VARIANTS: usize = 2;
/// Peak level of combat sounds, and of interface sounds, which play at
/// full gain and so are quieter at source.
const COMBAT_PEAK: f32 = 0.8;
const UI_PEAK: f32 = 0.45;

/// A kind of sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    /// A light direct-fire gun.
    Cannon,
    /// A heavy direct-fire gun, or one with a blast.
    HeavyCannon,
    /// Anti-air guns and flak.
    AntiAir,
    /// An artillery piece firing.
    Artillery,
    /// A long-range artillery structure firing.
    LongRangeGun,
    /// A missile launching.
    Missile,
    /// A bomb released.
    Bomb,
    /// A beam weapon starting to fire.
    Beam,
    /// A blast under 6 m.
    SmallBlast,
    /// A blast of 6 to 20 m.
    Blast,
    /// A blast of 20 m or more.
    BigBlast,
    /// A unit destroyed.
    UnitDeath,
    /// A structure destroyed.
    StructureDeath,
    /// A shot absorbed by a shield.
    ShieldHit,
    /// Acknowledging a move order, or any order without its own sound.
    Move,
    /// Acknowledging an attack or attack-move order.
    Attack,
    /// Acknowledging a build, repair, reclaim, production or upgrade
    /// order.
    Build,
    /// Alert: the player's units or structures are under attack.
    UnderAttack,
    /// Alert: a structure has been finished.
    StructureDone,
    /// Alert: a factory has produced a unit.
    UnitReady,
}

impl Cue {
    pub const ALL: [Cue; 20] = [
        Cue::Cannon,
        Cue::HeavyCannon,
        Cue::AntiAir,
        Cue::Artillery,
        Cue::LongRangeGun,
        Cue::Missile,
        Cue::Bomb,
        Cue::Beam,
        Cue::SmallBlast,
        Cue::Blast,
        Cue::BigBlast,
        Cue::UnitDeath,
        Cue::StructureDeath,
        Cue::ShieldHit,
        Cue::Move,
        Cue::Attack,
        Cue::Build,
        Cue::UnderAttack,
        Cue::StructureDone,
        Cue::UnitReady,
    ];
    pub const COUNT: usize = Self::ALL.len();

    pub fn index(self) -> usize {
        self as usize
    }

    /// Whether this is an interface sound: an order acknowledgement or an
    /// alert. These play centred, at full gain, at any zoom.
    pub fn is_ui(self) -> bool {
        matches!(
            self,
            Cue::Move
                | Cue::Attack
                | Cue::Build
                | Cue::UnderAttack
                | Cue::StructureDone
                | Cue::UnitReady
        )
    }

    /// The blast sound for a blast of radius `r` metres.
    pub fn blast(r: f32) -> Cue {
        if r < 6.0 {
            Cue::SmallBlast
        } else if r < 20.0 {
            Cue::Blast
        } else {
            Cue::BigBlast
        }
    }

    /// Versions synthesised.
    pub fn variants(self) -> usize {
        if self.is_ui() { 1 } else { VARIANTS }
    }

    /// The sound's samples, mono at [`RATE`], peaking at a fixed level.
    pub fn render(self, variant: usize) -> Vec<f32> {
        let v = variant as u32;
        // Variants differ in noise and by a few per cent in pitch.
        let p = 1.0 + 0.05 * (v as f32) * if v % 2 == 1 { -1.0 } else { 1.0 };
        let seed = 0x5EED_0000 ^ ((self.index() as u32) << 8) ^ v;
        let mut s = match self {
            Cue::Cannon => gun(seed, p, 0.35, 150.0, 55.0, 0.07, 3_000.0, 0.12),
            Cue::HeavyCannon => gun(seed, p * 0.8, 0.6, 110.0, 40.0, 0.12, 2_000.0, 0.22),
            Cue::AntiAir => anti_air(seed, p),
            Cue::Artillery => boom(seed, p, 1.2, 90.0, 30.0, 0.25, 1_500.0, 0.4),
            Cue::LongRangeGun => boom(seed, p * 0.8, 2.5, 60.0, 22.0, 0.5, 1_000.0, 0.9),
            Cue::Missile => missile(seed, p),
            Cue::Bomb => bomb(seed, p),
            Cue::Beam => beam(seed, p),
            Cue::SmallBlast => blast(seed, p, 0.6, 0.12, 2_500.0, 0.05),
            Cue::Blast => blast(seed, p, 1.1, 0.3, 2_000.0, 0.1),
            Cue::BigBlast => blast(seed, p * 0.8, 2.0, 0.6, 1_500.0, 0.2),
            Cue::UnitDeath => unit_death(seed, p),
            Cue::StructureDeath => structure_death(seed, p),
            Cue::ShieldHit => shield_hit(seed, p),
            Cue::Move => chime(&[(660.0, 0.0), (990.0, 0.07)], 0.06, 0.16, 0.25),
            Cue::Attack => chime(&[(880.0, 0.0), (587.0, 0.07)], 0.06, 0.16, 0.8),
            Cue::Build => chime(
                &[(523.0, 0.0), (659.0, 0.06), (784.0, 0.12)],
                0.06,
                0.24,
                0.25,
            ),
            Cue::UnderAttack => klaxon(),
            Cue::StructureDone => chime(
                &[(523.0, 0.0), (659.0, 0.09), (784.0, 0.18), (1_047.0, 0.27)],
                0.25,
                0.65,
                0.1,
            ),
            Cue::UnitReady => chime(&[(784.0, 0.0), (1_175.0, 0.1)], 0.2, 0.4, 0.1),
        };
        let peak = if self.is_ui() { UI_PEAK } else { COMBAT_PEAK };
        finish(&mut s, peak);
        s
    }
}

/// Every sound, synthesised once: each cue's variants in order.
pub struct Bank {
    sounds: Vec<Arc<[f32]>>,
    /// Where each cue's variants start in `sounds`.
    first: [usize; Cue::COUNT],
}

impl Bank {
    pub fn new() -> Self {
        let mut sounds = Vec::new();
        let mut first = [0; Cue::COUNT];
        for cue in Cue::ALL {
            first[cue.index()] = sounds.len();
            for v in 0..cue.variants() {
                sounds.push(Arc::from(cue.render(v)));
            }
        }
        Self { sounds, first }
    }

    /// The samples of `cue`'s variant `v`, wrapping past the last.
    pub fn get(&self, cue: Cue, v: usize) -> &Arc<[f32]> {
        &self.sounds[self.first[cue.index()] + v % cue.variants()]
    }

    /// Total samples held.
    pub fn samples(&self) -> usize {
        self.sounds.iter().map(|s| s.len()).sum()
    }
}

/// A sample count for `secs` seconds.
fn len(secs: f32) -> usize {
    (secs * RATE as f32) as usize
}

/// Seconds at sample `i`.
fn at(i: usize) -> f32 {
    i as f32 / RATE as f32
}

/// White noise from a xorshift generator, in [-1, 1).
struct Noise(u32);

impl Noise {
    fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

/// A rise over `attack` seconds and an exponential decay with time
/// constant `decay`.
fn env(t: f32, attack: f32, decay: f32) -> f32 {
    (1.0 - (-t / attack.max(1e-4)).exp()) * (-t / decay).exp()
}

/// A frequency gliding from `from` to `to` with time constant `tau`.
fn glide(t: f32, from: f32, to: f32, tau: f32) -> f32 {
    to + (from - to) * (-t / tau).exp()
}

/// A sine oscillator whose frequency may change every sample.
#[derive(Default)]
struct Osc(f32);

impl Osc {
    fn sine(&mut self, freq: f32) -> f32 {
        self.0 = (self.0 + freq / RATE as f32).fract();
        (TAU * self.0).sin()
    }

    /// A band-limited enough sawtooth for low notes: the first harmonics.
    fn buzz(&mut self, freq: f32) -> f32 {
        self.0 = (self.0 + freq / RATE as f32).fract();
        let x = TAU * self.0;
        x.sin() + 0.5 * (2.0 * x).sin() + 0.33 * (3.0 * x).sin() + 0.25 * (4.0 * x).sin()
    }
}

/// A state-variable filter (topology-preserving transform), stable at
/// every cut-off and resonance.
#[derive(Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    /// Filters `x` at cut-off `fc` with quality `q`, returning the low-pass
    /// and band-pass outputs.
    fn run(&mut self, x: f32, fc: f32, q: f32) -> (f32, f32) {
        let g = (PI * fc.clamp(10.0, 0.45 * RATE as f32) / RATE as f32).tan();
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1)
    }

    fn low(&mut self, x: f32, fc: f32) -> f32 {
        self.run(x, fc, 0.707).0
    }

    fn band(&mut self, x: f32, fc: f32, q: f32) -> f32 {
        self.run(x, fc, q).1
    }
}

/// A gunshot: a thump falling in pitch, a sharp crack and a rumbling
/// tail of filtered noise.
#[allow(clippy::too_many_arguments)]
fn gun(
    seed: u32,
    p: f32,
    secs: f32,
    from: f32,
    to: f32,
    body: f32,
    crack: f32,
    tail: f32,
) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut osc, mut f1, mut f2) = (Osc::default(), Svf::default(), Svf::default());
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            let w = n.next();
            osc.sine(p * glide(t, from, to, 0.04)) * env(t, 0.002, body)
                + f1.low(w, crack * p) * env(t, 0.0005, 0.02)
                + 0.6 * f2.low(w, 600.0 * p) * env(t, 0.005, tail)
        })
        .collect()
}

/// Two quick sharp pops, as of a twin anti-air gun.
fn anti_air(seed: u32, p: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut osc, mut f) = (Osc::default(), Svf::default());
    (0..len(0.2))
        .map(|i| {
            let t = at(i);
            let w = n.next();
            [0.0, 0.07]
                .iter()
                .filter(|&&s| t >= s)
                .map(|&s| {
                    let t = t - s;
                    f.band(w, 2_500.0 * p, 1.5) * 1.5 * env(t, 0.0005, 0.025)
                        + 0.5 * osc.sine(p * glide(t, 900.0, 300.0, 0.02)) * env(t, 0.001, 0.02)
                })
                .sum()
        })
        .collect()
}

/// A deep boom: a long falling thump and a roar whose brightness fades.
#[allow(clippy::too_many_arguments)]
fn boom(
    seed: u32,
    p: f32,
    secs: f32,
    from: f32,
    to: f32,
    body: f32,
    bright: f32,
    roar: f32,
) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut osc, mut f1, mut f2) = (Osc::default(), Svf::default(), Svf::default());
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            let w = n.next();
            let fc = bright * p * (-t / (0.25 * roar)).exp() + 120.0;
            osc.sine(p * glide(t, from, to, 0.08)) * env(t, 0.003, body)
                + 1.2 * f1.low(f2.low(w, fc), fc) * env(t, 0.002, roar)
        })
        .collect()
}

/// A missile: an ignition pop, then a hiss sweeping up and away.
fn missile(seed: u32, p: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut f1, mut f2) = (Svf::default(), Svf::default());
    let secs = 0.9;
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            let w = n.next();
            let fc = p * (700.0 + 2_800.0 * (t / secs).sqrt());
            f1.band(w, fc, 2.0) * 1.6 * env(t, 0.05, 0.3)
                + f2.low(w, 1_200.0 * p) * env(t, 0.0005, 0.03)
        })
        .collect()
}

/// A bomb's falling whistle with a little hiss.
fn bomb(seed: u32, p: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut osc, mut f) = (Osc::default(), Svf::default());
    let secs = 0.7;
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            let freq = p * (1_400.0 - 700.0 * t / secs);
            let fade = env(t, 0.06, 0.35);
            0.5 * osc.sine(freq) * fade + 0.4 * f.band(n.next(), freq, 4.0) * fade
        })
        .collect()
}

/// A beam: a buzzing tone with fast vibrato over a bright zing.
fn beam(seed: u32, p: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut buzz, mut lfo, mut zing, mut f) = (
        Osc::default(),
        Osc::default(),
        Osc::default(),
        Svf::default(),
    );
    (0..len(0.35))
        .map(|i| {
            let t = at(i);
            let freq = p * (180.0 + 60.0 * lfo.sine(35.0));
            let e = env(t, 0.003, 0.12);
            0.5 * f.low(buzz.buzz(freq) + 0.2 * n.next(), 2_500.0) * e
                + 0.3 * zing.sine(p * glide(t, 1_400.0, 1_100.0, 0.05)) * e
        })
        .collect()
}

/// An explosion: a roar of noise whose brightness falls with time
/// constant `dim`, over a falling thump.
fn blast(seed: u32, p: f32, secs: f32, decay: f32, bright: f32, dim: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut osc, mut f1, mut f2) = (Osc::default(), Svf::default(), Svf::default());
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            let fc = bright * p * (-t / dim).exp() + 150.0;
            let roar = f1.low(f2.low(n.next(), fc), fc) * env(t, 0.001, decay);
            let thump = osc.sine(p * glide(t, 100.0, 35.0, 0.06)) * env(t, 0.002, 0.4 * decay);
            1.3 * roar + thump
        })
        .collect()
}

/// A unit's destruction: an explosion with a metallic clang.
fn unit_death(seed: u32, p: f32) -> Vec<f32> {
    let mut s = blast(seed, p, 1.2, 0.3, 2_000.0, 0.1);
    let mut partials = [(); 4].map(|_| Osc::default());
    for (i, x) in s.iter_mut().enumerate() {
        let t = at(i);
        let clang: f32 = partials
            .iter_mut()
            .zip([1.0, 2.76, 5.4, 8.93])
            .map(|(o, r)| o.sine(310.0 * p * r) / r)
            .sum();
        *x += 0.35 * clang * env(t, 0.001, 0.25);
    }
    s
}

/// A structure's destruction: a big explosion, a second one after it and
/// a long rumble.
fn structure_death(seed: u32, p: f32) -> Vec<f32> {
    let mut s = blast(seed, p * 0.75, 3.0, 0.9, 1_400.0, 0.3);
    let second = blast(seed ^ 0xA5A5, p * 0.9, 1.5, 0.35, 1_800.0, 0.15);
    let offset = len(0.4);
    for (x, y) in s[offset..].iter_mut().zip(second) {
        *x += 0.7 * y;
    }
    s
}

/// A shield absorbing a shot: a low throbbing hum over a ringing band of
/// noise.
fn shield_hit(seed: u32, p: f32) -> Vec<f32> {
    let mut n = Noise::new(seed);
    let (mut hum, mut throb, mut f) = (Osc::default(), Osc::default(), Svf::default());
    (0..len(0.5))
        .map(|i| {
            let t = at(i);
            let e = env(t, 0.002, 0.15);
            hum.sine(p * glide(t, 260.0, 180.0, 0.08)) * (0.6 + 0.4 * throb.sine(37.0)) * e
                + 0.8 * f.band(n.next(), 1_200.0 * p, 6.0) * e
        })
        .collect()
}

/// Notes of `(frequency, start seconds)`, each a soft tone ringing for
/// `ring` seconds, `bright` adding harmonics.
fn chime(notes: &[(f32, f32)], ring: f32, secs: f32, bright: f32) -> Vec<f32> {
    let mut oscs: Vec<(Osc, Osc)> = notes.iter().map(|_| Default::default()).collect();
    (0..len(secs))
        .map(|i| {
            let t = at(i);
            notes
                .iter()
                .zip(&mut oscs)
                .filter(|((_, start), _)| t >= *start)
                .map(|(&(f, start), (a, b))| {
                    let t = t - start;
                    (a.sine(f) + bright * b.sine(3.0 * f)) * env(t, 0.004, ring * 0.4)
                })
                .sum()
        })
        .collect()
}

/// An alarm: two tones alternating four times.
fn klaxon() -> Vec<f32> {
    let mut osc = Osc::default();
    let mut f = Svf::default();
    let step = 0.15;
    (0..len(4.0 * step + 0.05))
        .map(|i| {
            let t = at(i);
            let k = (t / step) as u32;
            let freq = if k.is_multiple_of(2) { 740.0 } else { 554.0 };
            let local = t - k as f32 * step;
            let gate = if k < 4 { env(local, 0.005, 0.2) } else { 0.0 };
            f.low(osc.buzz(freq), 2_000.0) * gate
        })
        .collect()
}

/// Scales `s` to peak at `peak`, and fades its ends so it starts and
/// stops without a click.
fn finish(s: &mut [f32], peak: f32) {
    let fade_in = len(0.001).min(s.len());
    let fade_out = len(0.01).min(s.len());
    for (i, x) in s.iter_mut().take(fade_in).enumerate() {
        *x *= i as f32 / fade_in as f32;
    }
    let n = s.len();
    for (i, x) in s.iter_mut().skip(n - fade_out).enumerate() {
        *x *= 1.0 - (i + 1) as f32 / fade_out as f32;
    }
    let max = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if max > 0.0 {
        let k = peak / max;
        for x in s.iter_mut() {
            *x *= k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesis_is_deterministic() {
        for cue in Cue::ALL {
            for v in 0..cue.variants() {
                assert_eq!(cue.render(v), cue.render(v), "{cue:?} variant {v}");
            }
        }
    }

    #[test]
    fn sounds_stay_within_bounds_and_end_silent() {
        for cue in Cue::ALL {
            for v in 0..cue.variants() {
                let s = cue.render(v);
                let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(s.iter().all(|x| x.is_finite()), "{cue:?}");
                let want = if cue.is_ui() { UI_PEAK } else { COMBAT_PEAK };
                assert!((peak - want).abs() < 1e-4, "{cue:?} peaks at {peak}");
                assert!(s[0].abs() < 1e-6 && s[s.len() - 1].abs() < 1e-6, "{cue:?}");
                // Sounds are short, so a voice frees up quickly.
                assert!((0.1..=3.0).contains(&(s.len() as f32 / RATE as f32)));
            }
        }
    }

    #[test]
    fn variants_and_cues_differ() {
        let bank = Bank::new();
        let a = bank.get(Cue::Cannon, 0);
        assert_ne!(a, bank.get(Cue::Cannon, 1));
        assert_ne!(a, bank.get(Cue::HeavyCannon, 0));
        // An interface cue has one version, which every variant gives.
        assert_eq!(bank.get(Cue::Move, 0), bank.get(Cue::Move, 1));
        // Under 10 MB of samples.
        assert!(bank.samples() * 4 < 10 << 20, "{} samples", bank.samples());
    }

    #[test]
    fn bigger_blasts_last_longer() {
        let secs = |c: Cue| c.render(0).len();
        assert!(secs(Cue::SmallBlast) < secs(Cue::Blast));
        assert!(secs(Cue::Blast) < secs(Cue::BigBlast));
        assert_eq!(Cue::blast(2.0), Cue::SmallBlast);
        assert_eq!(Cue::blast(10.0), Cue::Blast);
        assert_eq!(Cue::blast(30.0), Cue::BigBlast);
    }

    #[test]
    fn cue_indices_follow_all() {
        for (k, cue) in Cue::ALL.iter().enumerate() {
            assert_eq!(cue.index(), k);
        }
    }
}
