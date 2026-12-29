//! Stratos viewer: a minimal Bevy client that drives the simulation at
//! 10 Hz. It shows a scripted two-player match, or runs a skirmish
//! against AI players. It records every match to a replay file, plays
//! replays back, and saves and loads games.
//!
//! Run with `cargo run --release -p client`. Pass `--help` for the
//! commands; they are defined in `options.rs`.

#![forbid(unsafe_code)]

// Linked only for its dependency features; see crates/workspace-hack.
use workspace_hack as _;

mod audio;
mod battle;
mod camera;
mod controls;
mod demo;
mod faction_panel;
mod feedback;
mod frame;
mod frame_bench;
mod fx;
mod gallery;
mod hud;
mod icons;
mod instancing;
mod intel;
mod lighting;
mod link;
mod markers;
mod models;
mod options;
mod overlay;
mod rail;
mod recording;
mod select;
mod survey;
mod terrain;
mod ui;
mod view;
mod warm_up;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai::{AiDriver, AiPlayer, Difficulty, Threads};
use bevy::app::ScheduleRunnerPlugin;
use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::time::TimeUpdateStrategy;
use bevy::window::{ExitCondition, WindowCloseRequested, WindowResolution};
use bevy::winit::WinitPlugin;
use sim::{
    Controller, Divergence, MapSpec, PhaseTimings, Playback, Recorder, Replay, SaveInfo, Sim,
    generate_skirmish_map,
};

use crate::demo::{Demo, DemoStats};
pub use crate::options::{Focus, Options, Select, Skirmish, StartZoom};
use crate::recording::RecordTo;
use crate::survey::Survey;

/// Match seed for the terrain, the simulation and the demo driver.
pub const SEED: u64 = 0x5EED_0002;
/// A 10 km test map at 10 m spacing.
pub const MAP_SAMPLES: u32 = 1_001;
/// Ticks kept for the mean tick time in the HUD.
const TICK_TIME_WINDOW: usize = 100;
/// Frames to wait before taking a `dev shot` picture.
const SCREENSHOT_DELAY_FRAMES: u32 = 30;
/// The file F6 saves to and F9 loads from.
pub const QUICKSAVE: &str = "saves/quick.save";
/// Ticks between writes of the replay being recorded, so a crash loses
/// at most a minute of it.
const RECORD_WRITE_TICKS: u32 = 600;
/// Size of the window, and of the offscreen image `dev shot` renders.
pub const VIEW_SIZE: UVec2 = UVec2::new(1600, 900);

/// Who plays a side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerKind {
    Human,
    Ai(Difficulty),
    /// The scripted demo's driver.
    Scripted,
    /// Nobody: the side issues no commands.
    Idle,
}

/// What issues the non-human players' commands.
pub enum Driver {
    Demo(Box<Demo>),
    Ai(AiDriver),
    /// A replay: every command comes from the recording.
    Replay(Box<Playback>),
}

/// The simulation, its computer players and tick timings.
#[derive(Resource)]
pub struct Game {
    pub sim: Sim,
    pub players: usize,
    pub driver: Driver,
    /// Who plays each side.
    pub kinds: Vec<PlayerKind>,
    pub survey: Survey,
    pub last_tick: Duration,
    /// Time the driver took before the last tick: the demo's script, or
    /// taking AI snapshots and waiting for AI results.
    pub last_driver: Duration,
    recent_ticks: VecDeque<Duration>,
    recent_phases: VecDeque<PhaseTimings>,
    /// Records the match, with the file it goes to and where the next
    /// recording goes.
    recorder: Option<(Recorder, PathBuf, RecordTo)>,
    /// A message for the status line, with when it was set.
    pub notice: Option<(String, Instant)>,
}

impl Game {
    fn with_driver(sim: Sim, players: usize, driver: Driver, kinds: Vec<PlayerKind>) -> Self {
        let mut survey = Survey::new(players);
        survey.update(&sim);
        Self {
            sim,
            players,
            driver,
            kinds,
            survey,
            last_tick: Duration::ZERO,
            last_driver: Duration::ZERO,
            recent_ticks: VecDeque::with_capacity(TICK_TIME_WINDOW),
            recent_phases: VecDeque::with_capacity(TICK_TIME_WINDOW),
            recorder: None,
            notice: None,
        }
    }

    /// The scripted demo, with both sides scripted.
    fn demo() -> Self {
        let (map, info) = generate_skirmish_map(SEED, MAP_SAMPLES, demo::PLAYERS);
        let map = Arc::new(map);
        let demo = Demo::new(SEED, map.extent(), &info);
        let mut sim = Sim::new_match(SEED, map, Arc::new(info), demo::PLAYERS);
        sim.set_map_spec(MapSpec::Skirmish {
            seed: SEED,
            samples: MAP_SAMPLES,
            players: demo::PLAYERS as u8,
        });
        let kinds = vec![PlayerKind::Scripted; demo::PLAYERS];
        Self::with_driver(sim, demo::PLAYERS, Driver::Demo(Box::new(demo)), kinds)
    }

    /// A skirmish: the human as player 1 unless spectating, then the AI
    /// players.
    fn skirmish(setup: &Skirmish) -> Self {
        let players = setup.players();
        let samples = setup.map_km * 100 + 1;
        let (map, info) = generate_skirmish_map(setup.seed, samples, players);
        let mut sim = Sim::new_match(setup.seed, Arc::new(map), Arc::new(info), players);
        sim.set_map_spec(MapSpec::Skirmish {
            seed: setup.seed,
            samples,
            players: players as u8,
        });
        sim.set_factions(players, &setup.factions);
        let first = usize::from(!setup.spectate);
        let ais: Vec<AiPlayer> = (0..setup.ai)
            .map(|k| AiPlayer {
                player: (first + k) as u8,
                difficulty: setup.difficulty(k),
            })
            .collect();
        let mut kinds = vec![PlayerKind::Human; first];
        kinds.extend(ais.iter().map(|a| PlayerKind::Ai(a.difficulty)));
        let driver = AiDriver::new(&mut sim, &ais, Threads::Workers(setup.ai.min(4)));
        Self::with_driver(sim, players, Driver::Ai(driver), kinds)
    }

    /// A game from a save: the same players, with new drivers for the
    /// computer players. `reuse` lends its map if the save's is the same.
    fn from_save(bytes: &[u8], reuse: Option<&Sim>) -> Result<Self, String> {
        let (mut sim, info) = Sim::load(bytes, reuse).map_err(|e| e.to_string())?;
        let players = player_count(&sim, &info)?;
        let mut kinds = Vec::with_capacity(players);
        let mut ais = Vec::new();
        let mut scripted = [false; demo::PLAYERS];
        for (p, c) in info.controllers.iter().enumerate() {
            kinds.push(match *c {
                Controller::Human => PlayerKind::Human,
                Controller::Script => {
                    *scripted
                        .get_mut(p)
                        .ok_or("only the demo's two players can be scripted")? = true;
                    PlayerKind::Scripted
                }
                Controller::Ai { level } => {
                    let difficulty = Difficulty::from_level(level)
                        .ok_or_else(|| format!("unknown AI difficulty {level}"))?;
                    ais.push(AiPlayer {
                        player: p as u8,
                        difficulty,
                    });
                    PlayerKind::Ai(difficulty)
                }
                Controller::None => PlayerKind::Idle,
            });
        }
        let driver = if scripted.contains(&true) {
            if players != demo::PLAYERS || !ais.is_empty() {
                return Err("a scripted game has two players and no AI".into());
            }
            let mut d = Demo::new(sim.seed(), sim.heightmap().extent(), sim.map_info());
            d.scripted = scripted;
            // The wave counts the demo kept when the game was saved.
            if let Some(stats) = DemoStats::from_bytes(&info.client) {
                d.stats = stats;
            }
            Driver::Demo(Box::new(d))
        } else {
            let threads = Threads::Workers(ais.len().clamp(1, 4));
            Driver::Ai(AiDriver::new(&mut sim, &ais, threads))
        };
        Ok(Self::with_driver(sim, players, driver, kinds))
    }

    /// A replay's playback, starting from its first tick.
    fn from_replay(replay: Replay) -> Result<Self, String> {
        let playback = Playback::new(replay).map_err(|e| e.to_string())?;
        let sim = playback.sim().clone();
        let info = playback.info().clone();
        let players = player_count(&sim, &info)?;
        let kinds = info
            .controllers
            .iter()
            .map(|c| match *c {
                Controller::Human => PlayerKind::Human,
                Controller::Script => PlayerKind::Scripted,
                Controller::Ai { level } => {
                    PlayerKind::Ai(Difficulty::from_level(level).unwrap_or(Difficulty::Normal))
                }
                Controller::None => PlayerKind::Idle,
            })
            .collect();
        Ok(Self::with_driver(
            sim,
            players,
            Driver::Replay(Box::new(playback)),
            kinds,
        ))
    }

    /// Who plays each side, for saves and replays.
    fn controllers(&self) -> Vec<Controller> {
        self.kinds
            .iter()
            .map(|k| match *k {
                PlayerKind::Human => Controller::Human,
                PlayerKind::Ai(d) => Controller::Ai { level: d.level() },
                PlayerKind::Scripted => Controller::Script,
                PlayerKind::Idle => Controller::None,
            })
            .collect()
    }

    /// The first human player, whom the viewer controls.
    pub fn human(&self) -> Option<u8> {
        (!self.is_replay())
            .then(|| self.kinds.iter().position(|k| *k == PlayerKind::Human))
            .flatten()
            .map(|p| p as u8)
    }

    fn save_info(&self) -> SaveInfo {
        SaveInfo {
            label: self
                .title(self.human())
                .trim_start_matches("Stratos - ")
                .to_owned(),
            controllers: self.controllers(),
            client: match &self.driver {
                Driver::Demo(d) => d.stats.to_bytes(),
                Driver::Ai(_) | Driver::Replay(_) => Vec::new(),
            },
        }
    }

    /// The whole game as a save. Waits for any AI decisions still being
    /// made, so the loaded game continues exactly as this one does.
    pub fn save(&mut self) -> Vec<u8> {
        if let Driver::Ai(ai) = &mut self.driver {
            ai.flush(&mut self.sim);
        }
        self.sim.save(&self.save_info())
    }

    /// Saves to `path`, creating its folder.
    pub fn save_to(&mut self, path: &std::path::Path) -> std::io::Result<usize> {
        let bytes = self.save();
        sim::replay::write_atomic(path, &bytes)?;
        Ok(bytes.len())
    }

    /// Replaces this game with the save at `path`, which must be of the
    /// same map, with the same players, and the same side for the viewer.
    pub fn load_from(&mut self, path: &std::path::Path) -> Result<(), String> {
        if self.is_replay() {
            return Err("a replay cannot load a save".into());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let game = Self::from_save(&bytes, Some(&self.sim))?;
        if game.sim.heightmap().digest() != self.sim.heightmap().digest() {
            return Err("the save is of another map".into());
        }
        if game.players != self.players || game.human() != self.human() {
            return Err("the save has other players".into());
        }
        self.write_replay();
        let record = self.recorder.take().map(|(_, _, to)| to);
        *self = game;
        if let Some(to) = record {
            self.record_to(to);
        }
        Ok(())
    }

    /// Starts recording the match from now, to a new file if `to` is a
    /// folder, and returns the file.
    fn record_to(&mut self, to: RecordTo) -> PathBuf {
        let recorder = Recorder::new(&self.sim, &self.save_info());
        let path = to.start();
        self.recorder = Some((recorder, path.clone(), to));
        path
    }

    /// Writes the replay recorded so far, if recording, and its copy as
    /// the latest recording.
    pub fn write_replay(&mut self) {
        let Some((recorder, path, to)) = &self.recorder else {
            return;
        };
        let bytes = recorder.replay(&self.sim).to_bytes();
        let written = sim::replay::write_atomic(path, &bytes).and_then(|()| match to.latest() {
            Some(latest) => sim::replay::write_atomic(&latest, &bytes),
            None => Ok(()),
        });
        if let Err(e) = written {
            eprintln!("replay: {}: {e}", path.display());
            self.notice = Some((format!("Recording failed: {e}"), Instant::now()));
            self.recorder = None;
        }
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.driver, Driver::Replay(_))
    }

    /// For a replay: its first and last tick, and the first tick this
    /// build computed differently, if any yet.
    pub fn replay_status(&self) -> Option<(u32, u32, Option<Divergence>)> {
        let Driver::Replay(p) = &self.driver else {
            return None;
        };
        Some((p.replay().start_tick, p.replay().end_tick, p.divergence()))
    }

    /// For a replay: moves to `tick`, back by restarting from the latest
    /// snapshot before it.
    pub fn seek(&mut self, tick: u32) {
        let Driver::Replay(p) = &mut self.driver else {
            return;
        };
        p.swap_sim(&mut self.sim);
        let result = p.seek(tick);
        p.swap_sim(&mut self.sim);
        if let Err(e) = result {
            self.notice = Some((format!("Seek failed: {e}"), Instant::now()));
        }
        self.survey = Survey::new(self.players);
        self.survey.update(&self.sim);
        self.recent_ticks.clear();
        self.recent_phases.clear();
    }

    pub fn player_kind(&self, p: u8) -> PlayerKind {
        self.kinds
            .get(usize::from(p))
            .copied()
            .unwrap_or(PlayerKind::Scripted)
    }

    /// The HUD's title.
    pub fn title(&self, control: Option<u8>) -> String {
        match (&self.driver, control) {
            (Driver::Demo(_), Some(_)) => "Stratos - blue against the scripted red player".into(),
            (Driver::Demo(_), None) => "Stratos - scripted demo".into(),
            (Driver::Ai(_), Some(_)) => format!(
                "Stratos - skirmish against {} AI player{}",
                self.players - 1,
                if self.players > 2 { "s" } else { "" }
            ),
            (Driver::Ai(_), None) => format!("Stratos - {} AI players", self.players),
            (Driver::Replay(p), _) => format!("Stratos - replay: {}", p.info().label),
        }
    }

    /// Waves a scripted player has launched.
    pub fn waves(&self, p: usize) -> Option<u32> {
        match &self.driver {
            Driver::Demo(d) => d.stats.waves.get(p).copied(),
            Driver::Ai(_) | Driver::Replay(_) => None,
        }
    }

    pub fn driver_name(&self) -> &'static str {
        match self.driver {
            Driver::Demo(_) => "demo driver",
            Driver::Ai(_) => "AI driver",
            Driver::Replay(_) => "replay",
        }
    }

    /// Each AI player's mean and worst decision time, for the HUD.
    pub fn ai_times(&self) -> String {
        let Driver::Ai(ai) = &self.driver else {
            return String::new();
        };
        let mut s = String::from("\nAI decisions, mean/worst ms:");
        for (a, t) in ai.stats() {
            s.push_str(&format!(
                "  p{} {:.2}/{:.2}",
                a.player + 1,
                t.mean().as_secs_f64() * 1e3,
                t.worst.as_secs_f64() * 1e3
            ));
        }
        s
    }

    /// Player `p`'s start position.
    pub fn start(&self, p: u8) -> sim::Vec2 {
        let starts = &self.sim.map_info().starts;
        starts
            .get(usize::from(p))
            .or(starts.first())
            .copied()
            .unwrap_or(self.sim.heightmap().extent() * 0.5)
    }

    /// Lets the computer players issue this tick's commands, then runs it.
    pub fn step(&mut self) {
        let t = Instant::now();
        match &mut self.driver {
            Driver::Demo(d) => d.issue(&mut self.sim),
            Driver::Ai(ai) => ai.before_tick(&mut self.sim),
            Driver::Replay(_) => {}
        }
        self.last_driver = t.elapsed();
        let t = Instant::now();
        if let Driver::Replay(p) = &mut self.driver {
            p.swap_sim(&mut self.sim);
            let ran = p.step().is_some();
            p.swap_sim(&mut self.sim);
            if !ran {
                return;
            }
        } else if self.recorder.is_none() {
            // Only the replay being recorded reads the state hash.
            self.sim.tick_unhashed();
        } else {
            let hash = self.sim.tick();
            if let Some((r, ..)) = &mut self.recorder {
                r.record(&self.sim, hash);
                let tick = self.sim.current_tick();
                let ended = self.sim.match_state().result().map(|r| r.tick + 1);
                if tick.is_multiple_of(RECORD_WRITE_TICKS) || ended == Some(tick) {
                    self.write_replay();
                }
            }
        }
        self.last_tick = t.elapsed();
        self.survey.update(&self.sim);
        if self.recent_ticks.len() == TICK_TIME_WINDOW {
            self.recent_ticks.pop_front();
            self.recent_phases.pop_front();
        }
        self.recent_ticks.push_back(self.last_tick);
        self.recent_phases.push_back(self.sim.timings());
    }

    /// Mean time per simulation phase over the last [`TICK_TIME_WINDOW`]
    /// ticks, in the order of [`PhaseTimings::NAMES`].
    pub fn mean_phases(&self) -> [Duration; PhaseTimings::COUNT] {
        let n = self.recent_phases.len().max(1) as u32;
        let mut sum = [Duration::ZERO; PhaseTimings::COUNT];
        for t in &self.recent_phases {
            for (s, d) in sum.iter_mut().zip(t.as_array()) {
                *s += d;
            }
        }
        sum.map(|s| s / n)
    }

    /// Mean simulation tick time over the last [`TICK_TIME_WINDOW`] ticks.
    pub fn mean_tick(&self) -> Duration {
        let n = self.recent_ticks.len().max(1) as u32;
        self.recent_ticks.iter().sum::<Duration>() / n
    }
}

/// The number of players in a save, which must agree with the state.
fn player_count(sim: &Sim, info: &SaveInfo) -> Result<usize, String> {
    let n = info.controllers.len();
    let owned = |o: &u8| usize::from(*o) < n;
    if !(1..=8).contains(&n)
        || n > sim.map_info().starts.len()
        || !sim.units().owners().iter().all(owned)
        || !sim.structures().owners().iter().all(owned)
    {
        return Err(format!("the save lists {n} players for its state"));
    }
    Ok(n)
}

/// Converts a simulation point (z up, y north) to Bevy's frame (y up,
/// -z north).
pub fn to_world(p: sim::Vec3) -> Vec3 {
    Vec3::new(p.x, p.z, -p.y)
}

/// The simulation ground point under a Bevy point.
pub fn to_ground(p: Vec3) -> sim::Vec2 {
    sim::Vec2::new(p.x, -p.z)
}

/// Where the state of a fast-forwarded scene is cached: the battle, or
/// the spectated demo, past its first tick. The name carries a hash of
/// the sources that decide the state, so a change to them starts afresh.
/// The cache lives beside the executable, so `cargo clean` clears it.
fn scene_cache(options: &Options) -> Option<std::path::PathBuf> {
    let fresh = options.replay.is_none() && options.load.is_none() && options.headless.is_none();
    let scene = if options.battle {
        "battle"
    } else if options.gallery.is_none() && options.skirmish.is_none() && !options.play {
        "demo"
    } else {
        return None;
    };
    if !fresh || options.start_tick == 0 || options.record.is_some() {
        return None;
    }
    let dir = std::env::current_exe().ok()?.parent()?.join("scene-cache");
    Some(dir.join(format!(
        "{scene}-{}-{}.strgsave",
        options.start_tick,
        env!("SCENE_SOURCE_HASH")
    )))
}

fn main() -> AppExit {
    let options = Options::from_args();

    if let Some(dir) = &options.export_samples {
        return match models::samples::export(dir) {
            Ok(()) => AppExit::Success,
            Err(e) => {
                eprintln!("cannot write {}: {e}", dir.display());
                AppExit::error()
            }
        };
    }

    let t = Instant::now();
    let cache = scene_cache(&options);
    let cached = cache
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| Game::from_save(&b, None).ok());
    let from_cache = cached.is_some();
    // The script plays both sides through any fast-forward; in `play-demo`
    // the viewer then takes blue over.
    let loaded = if let Some(game) = cached {
        Ok(game)
    } else if let Some(path) = &options.replay {
        Replay::read(path)
            .map_err(|e| e.to_string())
            .and_then(Game::from_replay)
    } else if let Some(path) = &options.load {
        std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| Game::from_save(&b, None))
    } else {
        Ok(if options.battle {
            battle::game()
        } else if options.gallery.is_some() {
            gallery::game()
        } else {
            match &options.skirmish {
                Some(setup) => Game::skirmish(setup),
                None => Game::demo(),
            }
        })
    };
    let mut game = loaded.unwrap_or_else(|e| {
        let path = options.replay.as_ref().or(options.load.as_ref());
        eprintln!(
            "{}: {e}",
            path.map_or(String::new(), |p| p.display().to_string())
        );
        std::process::exit(1);
    });
    if options.play
        && let Some(k) = game.kinds.first_mut()
    {
        *k = PlayerKind::Human;
    }
    if let Some(to) = &options.record {
        let path = game.record_to(to.clone());
        println!("recording to {}", path.display());
    }
    let samples = game.sim.heightmap().cols();
    println!(
        "map: {samples} × {samples} samples, {} players, in {:.2?}",
        game.players,
        t.elapsed()
    );
    if let Some(end) = options.headless {
        run_headless(&mut game, end);
        game.write_replay();
        if let Some(path) = &options.save {
            match game.save_to(path) {
                Ok(n) => println!("saved {n} bytes to {}", path.display()),
                Err(e) => {
                    eprintln!("{}: {e}", path.display());
                    return AppExit::error();
                }
            }
        }
        return AppExit::Success;
    }
    let t = Instant::now();
    if game.is_replay() {
        game.seek(options.start_tick);
    }
    let mut driver = Duration::ZERO;
    let mut ticks = Duration::ZERO;
    let mut phases = [Duration::ZERO; PhaseTimings::COUNT];
    // Inside a pool, the tick's parallel phases start from a worker
    // thread; from the main thread, each would wait for a worker to wake.
    let pool = rayon::ThreadPoolBuilder::new()
        .build()
        .expect("the fast-forward's thread pool starts");
    pool.install(|| {
        while game.sim.current_tick() < options.start_tick && !game.is_replay() {
            game.step();
            driver += game.last_driver;
            ticks += game.last_tick;
            for (s, d) in phases.iter_mut().zip(game.sim.timings().as_array()) {
                *s += d;
            }
        }
    });
    drop(pool);
    let units = game.sim.units().len();
    println!(
        "fast-forward: {} ticks in {:.2?}, {units} units{}",
        options.start_tick,
        t.elapsed(),
        if from_cache {
            ", from the scene cache"
        } else {
            ""
        }
    );
    if !ticks.is_zero() {
        let total = t.elapsed();
        let mut line = format!(
            "  driver {driver:.2?}, ticks {ticks:.2?}, other {:.2?}; phases in ms:",
            total.saturating_sub(driver + ticks)
        );
        for (name, d) in PhaseTimings::NAMES.iter().zip(phases) {
            line += &format!(" {name} {:.0}", d.as_secs_f64() * 1e3);
        }
        println!("{line}");
    }
    if let Some(path) = cache.filter(|_| !from_cache) {
        // A failed write only costs the next run its fast-forward.
        if let Err(e) = game.save_to(&path) {
            eprintln!("{}: {e}", path.display());
        }
    }
    game.recent_ticks.clear();
    game.recent_phases.clear();
    if let Driver::Demo(d) = &mut game.driver
        && options.load.is_none()
    {
        d.scripted[0] = !options.play;
    }
    let control = ui::Control {
        player: game.human(),
        players: game.players,
    };
    let viewpoint = if options.load.is_some() {
        control.player.or(options.viewpoint)
    } else {
        options.viewpoint
    };

    let mut app = App::new();
    // `dev shot` renders the camera into an image instead of a window,
    // so it works without a display. Winit is left out, and a plain loop
    // runs the schedule at 60 Hz.
    let plugins = if options.offscreen() {
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<WinitPlugin>()
    } else {
        DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Stratos".into(),
                resolution: WindowResolution::new(VIEW_SIZE.x, VIEW_SIZE.y),
                ..default()
            }),
            // `exit_on_close` ends the app instead. Bevy's own handler
            // despawns the window first, and winit then reports its
            // destruction for a window Bevy no longer knows, with a warning.
            close_when_requested: false,
            ..default()
        })
    };
    app.add_plugins((plugins, FrameTimeDiagnosticsPlugin::default()));
    if options.frame_bench.is_some() {
        // As fast as the renderer allows.
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::ZERO));
    } else if options.screenshot.is_some() {
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
        // A frame lasts the same however long it took, so the same
        // options give the same picture.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
    }
    app.insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.11)))
        .insert_resource(Time::<Fixed>::from_hz(f64::from(sim::TICK_RATE_HZ)))
        .insert_resource(game)
        .insert_resource(options.clone())
        .insert_resource(options.overlays)
        .insert_resource(control)
        .insert_resource(intel::Viewpoint(viewpoint))
        .insert_resource(intel::Coverage(options.coverage))
        .add_plugins((link::LinkPlugin, link::HeldGizmosPlugin, frame::FramePlugin))
        .add_systems(Update, save_keys.in_set(link::UsesGame))
        .add_systems(
            Last,
            (exit_on_close, write_replay_on_exit)
                .chain()
                .after(link::Launch),
        )
        .add_plugins((
            lighting::LightingPlugin,
            models::ModelsPlugin,
            instancing::InstancingPlugin,
            warm_up::WarmUpPlugin,
        ))
        .add_plugins((
            terrain::TerrainPlugin,
            camera::CameraPlugin,
            view::ViewPlugin,
            select::SelectPlugin,
            overlay::OverlayPlugin,
            hud::HudPlugin,
            fx::FxPlugin,
            ui::UiPlugin,
            intel::IntelPlugin,
        ))
        .add_plugins((
            feedback::FeedbackPlugin,
            controls::ControlsPlugin,
            markers::MarkersPlugin,
            audio::SoundPlugin,
            rail::RailPlugin,
        ));
    if options.screenshot.is_some() {
        app.add_systems(Update, take_screenshot);
    }
    if let Some(set) = options.gallery {
        app.add_plugins(gallery::GalleryPlugin(set));
    }
    if let Some(frames) = options.frame_bench {
        app.add_plugins(frame_bench::FrameBenchPlugin {
            frames,
            live: options.frame_bench_live,
            zoom: options.zoom_bench,
        });
    }
    app.run()
}

/// Runs the demo without a window, printing statistics as it goes.
fn run_headless(game: &mut Game, end: u32) {
    let t = Instant::now();
    while game.sim.current_tick() < end && game.sim.match_state().result().is_none() {
        game.step();
        let tick = game.sim.current_tick();
        if tick.is_multiple_of(300) || tick == end {
            let s = &game.survey;
            let p = game.sim.projectiles();
            let long = p
                .weapons()
                .iter()
                .filter(|w| w.def().range > sim::unit_types::LONG_RANGE_M)
                .count();
            println!(
                "tick {tick:5}: in contact {}, lost {:?}, wrecks {}, \
                 {long} long shells, mean tick {:.2?}",
                s.in_contact,
                s.losses,
                game.sim.wrecks().len(),
                game.mean_tick()
            );
            for (p, tier) in s.tier.iter().enumerate().take(game.players) {
                let e = game.sim.economy().player(p as u8).expect("demo player");
                println!(
                    "  p{p}: T{} mass {:.0}/{:.0} +{:.1} -{:.1}/s, energy {:.0}/{:.0} +{:.0} -{:.0}/s, \
                     eff {:.2}, {} units, {} structures",
                    tier,
                    e.mass,
                    e.mass_capacity,
                    e.mass_income,
                    e.mass_expense,
                    e.energy,
                    e.energy_capacity,
                    e.energy_income,
                    e.energy_expense,
                    e.efficiency,
                    e.units,
                    e.structures,
                );
                println!("      {}", demo::describe_side(&game.sim, p));
            }
        }
    }
    println!(
        "{end} ticks in {:.2?}, state hash {:016x}, result {:?}",
        t.elapsed(),
        game.sim.state_hash(),
        game.sim.match_state().result()
    );
    if let Driver::Ai(ai) = &game.driver {
        for (a, t) in ai.stats() {
            println!(
                "  AI p{} ({}): mean {:.2?}, worst {:.2?}",
                a.player + 1,
                a.difficulty.name(),
                t.mean(),
                t.worst
            );
        }
    }
}

/// F6 saves the game to [`QUICKSAVE`], F9 loads it.
fn save_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut game: ResMut<Game>,
    mut stale: ResMut<frame::FrameStale>,
) {
    let path = std::path::Path::new(QUICKSAVE);
    let notice = if keys.just_pressed(KeyCode::F6) {
        let t = Instant::now();
        match game.save_to(path) {
            Ok(n) => format!(
                "Saved tick {} to {QUICKSAVE} ({} KB, {:.0?})",
                game.sim.current_tick(),
                n / 1024,
                t.elapsed()
            ),
            Err(e) => format!("Save failed: {e}"),
        }
    } else if keys.just_pressed(KeyCode::F9) {
        match game.load_from(path) {
            Ok(()) => {
                *stale = frame::FrameStale::Reset;
                format!("Loaded tick {} from {QUICKSAVE}", game.sim.current_tick())
            }
            Err(e) => format!("Load failed: {e}"),
        }
    } else {
        return;
    };
    println!("{notice}");
    game.notice = Some((notice, Instant::now()));
}

/// Exits the app when the window's close button is pressed.
fn exit_on_close(
    mut closed: MessageReader<WindowCloseRequested>,
    mut exit: MessageWriter<AppExit>,
) {
    if closed.read().count() > 0 {
        exit.write(AppExit::Success);
    }
}

/// Writes the replay being recorded when the app exits.
fn write_replay_on_exit(world: &mut World, mut done: Local<bool>) {
    if *done || world.resource::<Messages<AppExit>>().is_empty() {
        return;
    }
    *done = true;
    link::bring_home(world);
    let mut game = world.resource_mut::<Game>();
    game.write_replay();
    if let Some((r, path, _)) = &game.recorder {
        println!(
            "replay: ticks {}..{} written to {}",
            r.start_tick(),
            game.sim.current_tick(),
            path.display()
        );
    }
}

/// Saves the offscreen image a few frames after start, then exits.
fn take_screenshot(
    mut commands: Commands,
    options: Res<Options>,
    target: Res<camera::OffscreenTarget>,
    mut frames: Local<u32>,
) {
    *frames += 1;
    if *frames != SCREENSHOT_DELAY_FRAMES {
        return;
    }
    let Some(path) = options.screenshot.clone() else {
        return;
    };
    let mut save = save_to_disk(path.clone());
    commands.spawn(Screenshot::image(target.0.clone())).observe(
        move |captured: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
            save(captured);
            println!("screenshot: {}", path.display());
            exit.write(AppExit::Success);
        },
    );
}

#[cfg(test)]
mod tests {
    use sim::Faction;

    use super::*;

    /// Runs `a` and `b` side by side for `ticks`, checking they keep step.
    fn keep_step(a: &mut Game, b: &mut Game, ticks: u32) {
        for _ in 0..ticks {
            a.step();
            b.step();
            assert_eq!(
                a.sim.state_hash(),
                b.sim.state_hash(),
                "tick {}",
                a.sim.current_tick()
            );
        }
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn loaded_demo_continues_identically() {
        let mut a = Game::demo();
        // The first losses come at about tick 9,000.
        while a.sim.current_tick() < 10_000 {
            a.step();
        }
        let bytes = a.save();
        let mut b = Game::from_save(&bytes, Some(&a.sim)).expect("the save loads");
        assert!(matches!(b.driver, Driver::Demo(_)));
        assert_eq!(b.kinds, a.kinds);
        // The HUD's counts carry over: waves from the save's client
        // section, losses from the simulation.
        assert!(a.waves(0).unwrap() > 0 && a.survey.losses.iter().sum::<u64>() > 0);
        for p in 0..2 {
            assert_eq!(b.waves(p), a.waves(p));
        }
        assert_eq!(b.survey.losses, a.survey.losses);
        keep_step(&mut a, &mut b, 1_200);
        assert!(!a.sim.wrecks().is_empty(), "the sides fought");
        assert_eq!(b.survey.losses, a.survey.losses);
        assert_eq!(b.waves(0), a.waves(0));
    }

    #[test]
    fn factions_set_up_a_skirmish() {
        let o = Options::from_args_iter(["--factions", "bastion,brood", "--ai", "2"]);
        let setup = o.expect("valid").skirmish.expect("a skirmish");
        let game = Game::skirmish(&setup);
        let of = |p| game.sim.faction(p);
        assert_eq!(
            [of(0), of(1), of(2)],
            [Faction::Bastion, Faction::Brood, Faction::Brood]
        );
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn loaded_skirmish_continues_identically() {
        let setup = Skirmish {
            ai: 2,
            difficulty: vec![Difficulty::Hard, Difficulty::Easy],
            factions: vec![Faction::Lattice, Faction::Brood],
            map_km: 10,
            spectate: true,
            seed: 3,
        };
        let mut a = Game::skirmish(&setup);
        while a.sim.current_tick() < 2_000 {
            a.step();
        }
        let bytes = a.save();
        let mut b = Game::from_save(&bytes, None).expect("the save loads");
        assert_eq!(b.kinds, a.kinds);
        assert_eq!(b.human(), None);
        assert_eq!(b.sim.faction(0), Faction::Lattice);
        keep_step(&mut a, &mut b, 1_200);
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn recorded_demo_plays_back() {
        let path =
            std::env::temp_dir().join(format!("stratos-client-test-{}.replay", std::process::id()));
        let mut a = Game::demo();
        a.kinds[0] = PlayerKind::Human;
        a.record_to(RecordTo::File(path.clone()));
        while a.sim.current_tick() < 2_500 {
            a.step();
        }
        a.write_replay();
        let replay = Replay::read(&path).expect("the replay reads");
        std::fs::remove_file(&path).ok();
        let mut b = Game::from_replay(replay).expect("the replay loads");
        assert_eq!(b.kinds, a.kinds);
        assert_eq!(b.human(), None, "a replay takes no orders");
        b.seek(1_000);
        b.seek(400);
        while b.sim.current_tick() < 2_500 {
            b.step();
        }
        let (start, end, divergence) = b.replay_status().expect("a replay");
        assert_eq!((start, end, divergence), (0, 2_500, None));
        assert_eq!(b.sim.state_hash(), a.sim.state_hash());
        // Past the end it stays put.
        b.step();
        assert_eq!(b.sim.current_tick(), 2_500);
    }
}
