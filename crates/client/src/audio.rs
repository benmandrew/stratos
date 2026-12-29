//! Sound: shots, blasts, deaths and shield hits from the game, order
//! acknowledgements, and alerts.
//!
//! Every sound is synthesised in code at start-up (see [`synth`]) and
//! mixed on a thread of its own (see [`mixer`]), so the frame only
//! decides what to start. After each tick the game's new shots, beams,
//! blasts, wrecks and shield hits become candidates, as do the viewer's
//! orders, notices and alerts from [`crate::feedback`], and any
//! [`SoundEvent`] another system sends. A candidate is
//! heard from the camera: quieter with distance beyond its cue's reach,
//! panned by its bearing, and quieter again at strategic zoom. Each frame
//! keeps the loudest candidate of each cue, louder when many arrive
//! together; a cue starts again only after its cool-down, and at most a
//! few combat sounds start per frame, fewer at strategic zoom. The mixer
//! plays at most [`mixer::MAX_VOICES`] at once.
//!
//! M toggles sound and PageUp and PageDown change the master volume.
//! Offscreen runs mix into a null sink and open no sound device;
//! `--no-audio` mixes nothing.

mod mixer;
mod synth;

use bevy::prelude::*;
use sim::wrecks::WreckSource;
use sim::{Layer, WeaponKind};

use crate::camera::RtsCamera;
use crate::feedback::{AlertEvent, NoticeEvent, NoticeKind, OrderEvent, OrderKind};
use crate::frame::Frame;
use crate::intel::Viewpoint;
use crate::link::{TickWindow, UsesGame};
use crate::{Game, Options, to_world};

pub use mixer::Sink;
use mixer::{Msg, Output, Play};
pub use synth::Cue;

/// Combat sounds started per frame at most, close up and at strategic
/// zoom. Interface sounds do not count.
const MAX_NEW_CLOSE: usize = 5;
const MAX_NEW_STRATEGIC: usize = 2;
/// Gain of combat sounds at strategic zoom, on top of distance.
const STRATEGIC_GAIN: f32 = 0.5;
/// Quieter candidates are dropped.
const MIN_GAIN: f32 = 0.02;
/// How far a sound's bearing pans it: 1 would put only sounds at right
/// angles to the view fully on one side.
const PAN_WIDTH: f32 = 1.6;
/// The most a crowd of candidates of one cue raises its loudest.
const MAX_CROWD_GAIN: f32 = 1.8;
/// Master volume step of PageUp and PageDown.
const VOLUME_STEP: f32 = 0.1;

/// A sound for the mixer to play. Systems outside this module send it
/// for alerts and notices: [`SoundEvent::ui`] for an interface sound,
/// [`SoundEvent::at`] for one heard from a place in the world.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct SoundEvent {
    pub cue: Cue,
    /// Where it happens, in Bevy world coordinates; `None` plays it
    /// centred at full gain.
    pub at: Option<Vec3>,
}

impl SoundEvent {
    pub fn ui(cue: Cue) -> Self {
        Self { cue, at: None }
    }

    #[allow(dead_code, reason = "for alerts heard from a place")]
    pub fn at(cue: Cue, at: Vec3) -> Self {
        Self { cue, at: Some(at) }
    }
}

impl Cue {
    /// The acknowledgement of an order.
    fn order(kind: OrderKind) -> Cue {
        match kind {
            OrderKind::Move | OrderKind::Rally | OrderKind::Stop | OrderKind::Cancel => Cue::Move,
            OrderKind::Guard | OrderKind::Load | OrderKind::Unload | OrderKind::Ferry => Cue::Move,
            OrderKind::Attack | OrderKind::AttackMove | OrderKind::Patrol => Cue::Attack,
            OrderKind::Build | OrderKind::Repair | OrderKind::Reclaim => Cue::Build,
        }
    }

    /// The chime for a notice.
    fn notice(kind: NoticeKind) -> Cue {
        match kind {
            NoticeKind::StructureFinished(_) | NoticeKind::UpgradeDone(_) => Cue::StructureDone,
            NoticeKind::UnitReady(_) => Cue::UnitReady,
        }
    }

    /// Within this distance of the camera, in metres, the sound plays at
    /// full gain; beyond it, gain falls in inverse proportion.
    fn reach(self) -> f32 {
        match self {
            Cue::Cannon | Cue::AntiAir | Cue::SmallBlast => 200.0,
            Cue::Beam | Cue::Missile | Cue::Bomb => 250.0,
            Cue::HeavyCannon | Cue::UnitDeath => 300.0,
            Cue::Artillery | Cue::Blast | Cue::ShieldHit => 400.0,
            Cue::BigBlast | Cue::StructureDeath => 800.0,
            Cue::LongRangeGun => 3_000.0,
            Cue::Move
            | Cue::Attack
            | Cue::Build
            | Cue::UnderAttack
            | Cue::StructureDone
            | Cue::UnitReady => f32::INFINITY,
        }
    }

    /// Seconds before the cue may start again.
    fn cooldown(self) -> f64 {
        match self {
            Cue::Cannon | Cue::AntiAir | Cue::SmallBlast => 0.06,
            Cue::HeavyCannon | Cue::Beam | Cue::Move | Cue::Attack | Cue::Build => 0.08,
            Cue::Missile | Cue::Blast | Cue::UnitDeath => 0.1,
            Cue::Artillery | Cue::ShieldHit => 0.12,
            Cue::Bomb | Cue::BigBlast => 0.2,
            Cue::StructureDeath => 0.25,
            Cue::LongRangeGun => 0.3,
            Cue::StructureDone => 1.0,
            Cue::UnderAttack => 2.0,
            // Factories finish units all the time.
            Cue::UnitReady => 3.0,
        }
    }

    /// The sound of a weapon firing.
    fn shot(w: &sim::Weapon) -> Cue {
        match w.kind {
            WeaponKind::Direct if !w.targets.hits(Layer::Land) => Cue::AntiAir,
            WeaponKind::Direct if w.damage_radius > 0.0 || w.damage >= 100.0 => Cue::HeavyCannon,
            WeaponKind::Direct => Cue::Cannon,
            WeaponKind::Ballistic if w.range > sim::unit_types::LONG_RANGE_M => Cue::LongRangeGun,
            WeaponKind::Ballistic => Cue::Artillery,
            WeaponKind::Homing { .. } => Cue::Missile,
            WeaponKind::Bomb => Cue::Bomb,
            WeaponKind::Instant { .. } => Cue::Beam,
            WeaponKind::Slug => Cue::LongRangeGun,
        }
    }
}

pub struct SoundPlugin;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        let options = app.world().resource::<Options>();
        let sink = sink_for(options.sound, options.offscreen());
        let audio = Audio::new(sink, options.volume, options.mute);
        app.insert_resource(audio)
            .init_resource::<Selector>()
            .init_resource::<Heard>()
            .add_message::<SoundEvent>()
            .add_systems(
                FixedUpdate,
                combat_sounds
                    .in_set(TickWindow::Read)
                    .after(crate::frame::Snapshot),
            )
            .add_systems(Update, sound_keys.in_set(UsesGame))
            .add_systems(PostUpdate, (feedback_sounds, start_sounds).chain());
    }
}

/// Where the mix goes: offscreen runs never open a device.
fn sink_for(asked: Sink, offscreen: bool) -> Sink {
    match asked {
        Sink::Device if offscreen => Sink::Null,
        s => s,
    }
}

/// The mixer, with the master volume and whether sound is off.
#[derive(Resource)]
pub struct Audio {
    out: Output,
    volume: f32,
    muted: bool,
    /// Picks variants and pitch.
    rng: u32,
}

impl Audio {
    fn new(sink: Sink, volume: f32, muted: bool) -> Self {
        let volume = volume.clamp(0.0, 1.0);
        let out = Output::start(sink, if muted { 0.0 } else { volume });
        match out.sink {
            Sink::Device => {}
            Sink::Null => info!("audio: mixing into a null sink; no sound device is open"),
            Sink::Off => info!("audio: off"),
        }
        Self {
            out,
            volume,
            muted,
            rng: 0x2545_f491,
        }
    }

    fn send_volume(&self) {
        let v = if self.muted { 0.0 } else { self.volume };
        self.out.send(Msg::Volume(v));
    }

    /// In [0, 1).
    fn random(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Where sounds are heard from: the camera.
#[derive(Clone, Copy, Debug)]
struct Listener {
    eye: Vec3,
    right: Vec3,
    strategic: bool,
}

impl Listener {
    fn new(camera: &Transform, rts: &RtsCamera) -> Self {
        Self {
            eye: camera.translation,
            right: camera.rotation * Vec3::X,
            strategic: rts.is_strategic(),
        }
    }

    /// The gain and pan, from -1 for left to 1 for right, of `cue` at
    /// `at`, if loud enough to hear.
    fn hear(&self, cue: Cue, at: Vec3) -> Option<(f32, f32)> {
        if cue.is_ui() {
            return Some((1.0, 0.0));
        }
        let d = at - self.eye;
        let dist = d.length().max(1.0);
        let mut gain = (cue.reach() / dist).min(1.0);
        if self.strategic {
            gain *= STRATEGIC_GAIN;
        }
        (gain >= MIN_GAIN).then(|| {
            (
                gain,
                (PAN_WIDTH * d.dot(self.right) / dist).clamp(-1.0, 1.0),
            )
        })
    }
}

/// Candidates for this frame and when each cue last started.
#[derive(Resource)]
struct Selector {
    /// The loudest candidate of each cue, as gain and pan.
    best: [Option<(f32, f32)>; Cue::COUNT],
    /// Candidates of each cue.
    counts: [u32; Cue::COUNT],
    /// When each cue last started, in seconds.
    last: [f64; Cue::COUNT],
}

impl Default for Selector {
    fn default() -> Self {
        Self {
            best: [None; Cue::COUNT],
            counts: [0; Cue::COUNT],
            last: [f64::NEG_INFINITY; Cue::COUNT],
        }
    }
}

impl Selector {
    fn offer(&mut self, cue: Cue, (gain, pan): (f32, f32)) {
        let k = cue.index();
        self.counts[k] += 1;
        if self.best[k].is_none_or(|(g, _)| gain > g) {
            self.best[k] = Some((gain, pan));
        }
    }

    /// The sounds to start at time `now`, as cue, gain and pan, loudest
    /// first: every interface sound and at most `max_combat` others, each
    /// past its cue's cool-down. Clears the candidates.
    fn take(&mut self, now: f64, max_combat: usize) -> Vec<(Cue, f32, f32)> {
        let mut out: Vec<(Cue, f32, f32)> = Vec::new();
        for cue in Cue::ALL {
            let k = cue.index();
            let (Some((gain, pan)), n) = (self.best[k].take(), std::mem::take(&mut self.counts[k]))
            else {
                continue;
            };
            if now - self.last[k] < cue.cooldown() {
                continue;
            }
            // A crowd sounds louder than one, though not much.
            let crowd = (1.0 + 0.2 * (n as f32).log2()).min(MAX_CROWD_GAIN);
            out.push((cue, gain * crowd, pan));
        }
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut combat = 0;
        out.retain(|(cue, ..)| {
            if cue.is_ui() {
                return true;
            }
            combat += 1;
            combat <= max_combat
        });
        for (cue, ..) in &out {
            self.last[cue.index()] = now;
        }
        out
    }
}

/// What combat sounds remember between ticks.
#[derive(Resource, Default)]
struct Heard {
    synced_tick: Option<u32>,
    /// The frame's reset count when last synced.
    resets: u32,
    /// The highest wreck ID seen; wreck IDs only grow.
    last_wreck: Option<u64>,
    /// Beams that fired in the last tick, by shooter and weapon slot,
    /// sorted.
    beams: Vec<(u64, u8)>,
    /// Shield pools after the last tick, by structure ID, sorted.
    shields: Vec<(u64, f32)>,
}

/// After each tick, offers its new shots, beams, blasts, wrecks and
/// shield hits that the viewpoint sees, as fx does for effects.
#[allow(clippy::too_many_arguments)]
fn combat_sounds(
    game: Res<Game>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    camera: Single<&Transform, With<Camera>>,
    frame: Res<Frame>,
    audio: Res<Audio>,
    mut heard: ResMut<Heard>,
    mut sel: ResMut<Selector>,
) {
    if !audio.out.is_on() {
        return;
    }
    if heard.resets != frame.resets {
        // A load or seek: nothing from before means anything now.
        *heard = Heard {
            resets: frame.resets,
            ..default()
        };
    }
    let tick = game.sim.current_tick();
    if heard.synced_tick == Some(tick) {
        return;
    }
    let first = heard.synced_tick.is_none();
    heard.synced_tick = Some(tick);
    let sim = &game.sim;
    let ear = Listener::new(&camera, &rts);
    let sees = |p: sim::Vec3| viewpoint.sees(sim, p.xy());
    let mut offer = |cue: Cue, p: sim::Vec3, own: bool| {
        if first {
            return;
        }
        if let Some(g) = ear.hear(cue, to_world(p))
            && (own || sees(p))
        {
            sel.offer(cue, g);
        }
    };

    let p = sim.projectiles();
    for k in 0..p.len() {
        if p.ages()[k] == 0 {
            let own = viewpoint.0 == Some(p.owners()[k]);
            offer(Cue::shot(p.weapons()[k].def()), p.positions()[k], own);
        }
    }

    let mut beams: Vec<(u64, u8)> = sim.beams().iter().map(|b| (b.source.0, b.slot)).collect();
    beams.sort_unstable();
    for b in sim.beams() {
        if heard.beams.binary_search(&(b.source.0, b.slot)).is_err() {
            offer(Cue::Beam, b.from, viewpoint.0 == Some(b.owner));
        }
    }
    heard.beams = beams;

    for i in sim.impacts().iter().filter(|i| i.radius > 0.0) {
        offer(Cue::blast(i.radius), i.pos, false);
    }

    let w = sim.wrecks();
    let last = heard.last_wreck;
    for k in 0..w.len() {
        let id = w.ids()[k].0;
        if last.is_some_and(|l| id <= l) {
            continue;
        }
        heard.last_wreck = Some(heard.last_wreck.map_or(id, |l| l.max(id)));
        let cue = match w.sources()[k] {
            WreckSource::Unit(_) => Cue::UnitDeath,
            WreckSource::Structure(_) => Cue::StructureDeath,
        };
        offer(cue, w.positions()[k], false);
    }

    let s = sim.structures();
    let mut shields = Vec::new();
    for (j, shield) in s.shields().iter().enumerate() {
        if !shield.is_up() {
            continue;
        }
        let id = s.ids()[j].0;
        shields.push((id, shield.hp));
        if let Ok(k) = heard.shields.binary_search_by_key(&id, |x| x.0)
            && shield.hp < heard.shields[k].1 - 1.0
        {
            offer(Cue::ShieldHit, s.shield_centre(j), false);
        }
    }
    shields.sort_unstable_by_key(|x| x.0);
    heard.shields = shields;
}

/// Acknowledges the viewer's orders and chimes for its notices and
/// alerts, from the messages `feedback` sends.
fn feedback_sounds(
    mut orders: MessageReader<OrderEvent>,
    mut notices: MessageReader<NoticeEvent>,
    mut alerts: MessageReader<AlertEvent>,
    mut sounds: MessageWriter<SoundEvent>,
) {
    let cues = (orders.read().map(|o| Cue::order(o.kind)))
        .chain(notices.read().map(|n| Cue::notice(n.kind)))
        .chain(alerts.read().map(|_| Cue::UnderAttack));
    sounds.write_batch(cues.map(SoundEvent::ui));
}

/// Starts this frame's sounds: those sent as [`SoundEvent`]s, with the
/// candidates from the game.
fn start_sounds(
    mut events: MessageReader<SoundEvent>,
    rts: Res<RtsCamera>,
    camera: Single<&Transform, With<Camera>>,
    time: Res<Time<Real>>,
    mut audio: ResMut<Audio>,
    mut sel: ResMut<Selector>,
) {
    if !audio.out.is_on() {
        events.clear();
        return;
    }
    let ear = Listener::new(&camera, &rts);
    for e in events.read() {
        let heard = match e.at {
            Some(at) => ear.hear(e.cue, at),
            None => Some((1.0, 0.0)),
        };
        if let Some(g) = heard {
            sel.offer(e.cue, g);
        }
    }
    let max = if ear.strategic {
        MAX_NEW_STRATEGIC
    } else {
        MAX_NEW_CLOSE
    };
    for (cue, gain, pan) in sel.take(time.elapsed_secs_f64(), max) {
        debug!("sound: {cue:?}, gain {gain:.2}, pan {pan:.2}");
        // Equal-power panning.
        let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let variant = (audio.random() * synth::VARIANTS as f32) as usize;
        let rate = if cue.is_ui() {
            1.0
        } else {
            0.94 + 0.12 * audio.random()
        };
        audio.out.send(Msg::Play(Play {
            cue,
            variant,
            left: gain * a.cos(),
            right: gain * a.sin(),
            rate,
        }));
    }
}

/// M turns sound off and on; PageUp and PageDown change the master
/// volume.
fn sound_keys(keys: Res<ButtonInput<KeyCode>>, mut audio: ResMut<Audio>, mut game: ResMut<Game>) {
    if !audio.out.is_on() {
        return;
    }
    if keys.just_pressed(KeyCode::KeyM) {
        audio.muted = !audio.muted;
    } else if keys.just_pressed(KeyCode::PageUp) {
        audio.volume = (audio.volume + VOLUME_STEP).min(1.0);
        audio.muted = false;
    } else if keys.just_pressed(KeyCode::PageDown) {
        audio.volume = (audio.volume - VOLUME_STEP).max(0.0);
        audio.muted = false;
    } else {
        return;
    }
    audio.send_volume();
    let notice = if audio.muted {
        "Sound off (M)".to_owned()
    } else {
        format!("Sound on, volume {:.0}%", audio.volume * 100.0)
    };
    game.notice = Some((notice, std::time::Instant::now()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ear(strategic: bool) -> Listener {
        Listener {
            eye: Vec3::ZERO,
            right: Vec3::X,
            strategic,
        }
    }

    #[test]
    fn offscreen_runs_open_no_device() {
        assert_eq!(sink_for(Sink::Device, true), Sink::Null);
        assert_eq!(sink_for(Sink::Off, true), Sink::Off);
        assert_eq!(sink_for(Sink::Device, false), Sink::Device);
        // Screenshots and frame benches are the offscreen runs.
        let mut o =
            Options::from_args_iter(["dev", "bench", "10", "--scene", "battle"]).expect("valid");
        assert!(o.offscreen() && sink_for(o.sound, o.offscreen()) == Sink::Null);
        o = Options::from_args_iter(["dev", "shot", "x.png"]).expect("valid");
        assert!(sink_for(o.sound, o.offscreen()) == Sink::Null);
        o = Options::from_args_iter(["dev", "view", "--no-audio", "--volume", "35"])
            .expect("valid");
        assert_eq!((o.sound, o.volume), (Sink::Off, 0.35));
        assert!(Options::from_args_iter(["--mute"]).expect("valid").mute);
    }

    #[test]
    fn sounds_fade_with_distance_and_zoom() {
        let near = ear(false).hear(Cue::Cannon, Vec3::new(0.0, 0.0, -100.0));
        assert_eq!(near, Some((1.0, 0.0)));
        let (far, _) = ear(false)
            .hear(Cue::Cannon, Vec3::new(0.0, 0.0, -1_000.0))
            .expect("heard");
        assert!((far - 0.2).abs() < 1e-6);
        let (zoomed, _) = ear(true)
            .hear(Cue::Cannon, Vec3::new(0.0, 0.0, -1_000.0))
            .expect("heard");
        assert!(zoomed < far);
        // A rifle shot across the map is not heard; the big gun is.
        let across = Vec3::new(0.0, 0.0, -20_000.0);
        assert_eq!(ear(true).hear(Cue::Cannon, across), None);
        assert!(ear(true).hear(Cue::LongRangeGun, across).is_some());
        // Interface sounds ignore both.
        assert_eq!(ear(true).hear(Cue::UnitReady, across), Some((1.0, 0.0)));
    }

    #[test]
    fn sounds_pan_by_bearing() {
        let (_, right) = ear(false)
            .hear(Cue::Blast, Vec3::new(300.0, 0.0, -10.0))
            .unwrap();
        let (_, left) = ear(false)
            .hear(Cue::Blast, Vec3::new(-300.0, 0.0, -10.0))
            .unwrap();
        assert!(right > 0.9 && left < -0.9);
        let (_, ahead) = ear(false)
            .hear(Cue::Blast, Vec3::new(0.0, 0.0, -300.0))
            .unwrap();
        assert_eq!(ahead, 0.0);
    }

    #[test]
    fn a_battle_starts_few_sounds() {
        let mut sel = Selector::default();
        let mut started = 0;
        // Ten seconds at 60 frames per second, every combat cue offered
        // by hundreds of units every frame.
        for frame in 0..600 {
            for cue in Cue::ALL.iter().filter(|c| !c.is_ui()) {
                for k in 0..300 {
                    sel.offer(*cue, (0.1 + 0.001 * k as f32, 0.0));
                }
            }
            let now = f64::from(frame) / 60.0;
            let out = sel.take(now, MAX_NEW_CLOSE);
            assert!(out.len() <= MAX_NEW_CLOSE);
            // The loudest of each cue, raised for the crowd.
            assert!(
                out.iter()
                    .all(|&(_, g, _)| g > 0.398 && g <= 0.4 * MAX_CROWD_GAIN)
            );
            started += out.len();
        }
        // Each cue's cool-down bounds its rate.
        let bound: f64 = Cue::ALL
            .iter()
            .filter(|c| !c.is_ui())
            .map(|c| 10.0 / c.cooldown() + 1.0)
            .sum();
        assert!((started as f64) <= bound, "{started} started");
        assert!(started > 100, "{started} started");
    }

    #[test]
    fn cooldowns_hold_back_repeats_but_not_others() {
        let mut sel = Selector::default();
        sel.offer(Cue::Cannon, (1.0, 0.0));
        assert_eq!(sel.take(0.0, 5).len(), 1);
        sel.offer(Cue::Cannon, (1.0, 0.0));
        sel.offer(Cue::Missile, (0.5, 0.0));
        let out = sel.take(0.01, 5);
        assert_eq!(out, vec![(Cue::Missile, 0.5, 0.0)]);
        // The held-back candidate was dropped, not kept for later.
        assert!(sel.take(1.0, 5).is_empty());
        sel.offer(Cue::Cannon, (1.0, 0.0));
        assert_eq!(sel.take(1.0, 5).len(), 1);
    }

    #[test]
    fn interface_sounds_pass_the_combat_cap() {
        let mut sel = Selector::default();
        for cue in Cue::ALL {
            sel.offer(cue, (0.5, 0.0));
        }
        let out = sel.take(0.0, 2);
        let ui = out.iter().filter(|(c, ..)| c.is_ui()).count();
        assert_eq!(ui, Cue::ALL.iter().filter(|c| c.is_ui()).count());
        assert_eq!(out.len() - ui, 2);
    }

    #[test]
    fn weapons_and_orders_have_sounds() {
        use sim::UnitTypeId;
        let weapon_cue = |t: UnitTypeId| Cue::shot(&t.def().weapons[0]);
        assert_eq!(weapon_cue(UnitTypeId::LIGHT_TANK), Cue::Cannon);
        let cues: Vec<Cue> = sim::unit_types::UNIT_TYPES
            .iter()
            .flat_map(|t| t.weapons.iter().map(Cue::shot))
            .collect();
        for want in [
            Cue::AntiAir,
            Cue::Artillery,
            Cue::Missile,
            Cue::Bomb,
            Cue::Beam,
        ] {
            assert!(cues.contains(&want), "no unit fires {want:?}");
        }
        assert_eq!(Cue::order(OrderKind::Stop), Cue::Move);
        assert_eq!(Cue::order(OrderKind::AttackMove), Cue::Attack);
        assert_eq!(Cue::order(OrderKind::Patrol), Cue::Attack);
        assert_eq!(Cue::order(OrderKind::Guard), Cue::Move);
        assert_eq!(Cue::order(OrderKind::Reclaim), Cue::Build);
        let ready = NoticeKind::UnitReady(sim::UnitTypeId::LIGHT_TANK);
        assert_eq!(Cue::notice(ready), Cue::UnitReady);
    }
}
