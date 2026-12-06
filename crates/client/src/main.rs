//! Strategos viewer: a minimal Bevy client that drives the simulation at
//! 10 Hz. It shows a scripted two-player match, or runs a skirmish
//! against AI players.
//!
//! Run with `cargo run --release -p client`. Pass `--help` for options.

#![forbid(unsafe_code)]

mod camera;
mod demo;
mod fx;
mod hud;
mod intel;
mod overlay;
mod select;
mod survey;
mod terrain;
mod ui;
mod view;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai::{AiDriver, AiPlayer, Difficulty, Threads};
use bevy::app::ScheduleRunnerPlugin;
use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::window::{ExitCondition, WindowResolution};
use bevy::winit::WinitPlugin;
use sim::{PhaseTimings, Sim, generate_skirmish_map};

use crate::demo::Demo;
use crate::overlay::Overlays;
use crate::survey::Survey;

/// Match seed for the terrain, the simulation and the demo driver.
const SEED: u64 = 0x5EED_0002;
/// A 10 km test map at 10 m spacing.
const MAP_SAMPLES: u32 = 1_001;
/// Default fast-forward for the spectator demo: 18 minutes of game time,
/// when both sides have T3 factories and their waves are fighting.
const DEFAULT_START_TICK: u32 = 10_800;
/// Ticks kept for the mean tick time in the HUD.
const TICK_TIME_WINDOW: usize = 100;
/// Frames to wait before taking a `--screenshot`.
const SCREENSHOT_DELAY_FRAMES: u32 = 30;
/// Size of the window, and of the offscreen image `--screenshot` renders.
pub const VIEW_SIZE: UVec2 = UVec2::new(1600, 900);

/// Which view to start in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartZoom {
    /// The whole map on screen, with icons.
    Strategic,
    /// Close to the ground over the heaviest fighting.
    Close,
}

#[derive(Resource, Clone, Debug)]
pub struct Options {
    pub start_tick: u32,
    pub screenshot: Option<PathBuf>,
    pub zoom: StartZoom,
    /// Run the demo without a window to this tick, printing statistics.
    pub headless: Option<u32>,
    /// Select every unit within this many metres of the starting view.
    pub select_radius: Option<f32>,
    /// Overlays on at start.
    pub overlays: Overlays,
    /// Player 1 is controlled from the viewer instead of the script.
    pub play: bool,
    /// Where a close start looks.
    pub focus: Focus,
    /// Camera distance for a close start, in metres.
    pub distance: f32,
    /// Start with player 1's engineers selected.
    pub select_engineers: bool,
    /// Start with player 1's land factories selected.
    pub select_factories: bool,
    /// Start placing a structure of this type, with its ghost at the
    /// centre of the view.
    pub ghost: Option<sim::StructureTypeId>,
    /// Start with the debug HUD hidden.
    pub no_hud: bool,
    /// Start with player 1's radar structures selected.
    pub select_radar: bool,
    /// Whose intel the spectator demo starts with: `None` for
    /// all-seeing.
    pub viewpoint: Option<u8>,
    /// Start with the coverage map in place of the fog.
    pub coverage: bool,
    /// A skirmish against AI players instead of the scripted demo.
    pub skirmish: Option<Skirmish>,
}

/// A skirmish's setup.
#[derive(Clone, Debug)]
pub struct Skirmish {
    /// AI players, 1 to 7, or 2 to 8 when spectating.
    pub ai: usize,
    /// Each AI player's difficulty, in order; the last repeats.
    pub difficulty: Vec<Difficulty>,
    /// Map size in kilometres.
    pub map_km: u32,
    /// Watch AI players only.
    pub spectate: bool,
    pub seed: u64,
}

impl Skirmish {
    pub fn players(&self) -> usize {
        self.ai + usize::from(!self.spectate)
    }

    /// The difficulty of the `k`th AI player.
    fn difficulty(&self, k: usize) -> Difficulty {
        self.difficulty
            .get(k)
            .or(self.difficulty.last())
            .copied()
            .unwrap_or(Difficulty::Normal)
    }
}

/// What a close start looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The heaviest fighting.
    Hotspot,
    /// Player 1's base.
    Base,
}

const USAGE: &str = "\
Usage: client [--skirmish [--ai N] [--difficulty LIST] [--map-km K]
               [--spectate] [--seed S]]
              [--play] [--start-tick N] [--zoom strategic|close]
              [--focus base|hotspot] [--distance METRES] [--select METRES]
              [--select-engineers] [--select-factories] [--select-radar]
              [--ghost TYPE] [--no-hud] [--viewpoint all|1|2] [--coverage]
              [--overlay LIST] [--screenshot PATH]
       client --headless N

  --skirmish         Play blue (player 1) against AI players on a generated
                     map, from the start of the match. Without it the
                     viewer shows the scripted two-player demo.
  --ai N             AI players in a skirmish: 1 to 7 (default 1), or 2 to
                     8 with --spectate (default 2).
  --difficulty LIST  Each AI player's difficulty, comma-separated, from
                     player 2 on (from player 1 with --spectate): easy,
                     normal (the default) or hard. The last one repeats.
                     Easy has 0.8x income and reacts in 2 s, normal 1x
                     and 1 s, hard 1.5x and 0.5 s.
  --map-km K         Skirmish map size: 10, 20 or 40 km (default 10 for two
                     players, otherwise 20).
  --spectate         Watch a skirmish of AI players only, all-seeing; V
                     cycles through each player's intel.
  --seed S           Skirmish seed for the map and the match (default
                     fixed).
  --play             Play blue (player 1) against the scripted red player,
                     with the build menu, factory panel and orders, seeing
                     what blue's intel shows. Without it both sides are
                     scripted and the viewer spectates.
  --start-tick N     Fast-forward the demo to tick N before showing it
                     (default 10800, 18 minutes of game time; 0 with
                     --play). With --play, the script plays blue until
                     then and the viewer takes over.
  --zoom MODE        Start the camera over the whole map (strategic, the
                     default) or close to the ground over the fighting.
  --focus WHERE      Start close to the ground over blue's base or the
                     heaviest fighting (the default for --zoom close).
  --distance METRES  Camera distance for a close start (default 450).
  --select METRES    Start with every unit within METRES of the centre of
                     the view selected.
  --select-engineers Start with blue's engineers selected.
  --select-factories Start with blue's land factories selected.
  --select-radar     Start with blue's radar structures selected, showing
                     their ranges.
  --ghost TYPE       Start placing a structure, such as t1-land-factory or
                     t1-energy-generator, with its ghost at the centre of
                     the view.
  --no-hud           Start with the debug HUD hidden (F4 shows it).
  --viewpoint WHO    Spectate through player 1's or player 2's intel, or
                     all-seeing (the default). V cycles them while running.
  --coverage         Start with the coverage map, vision in green and radar
                     in blue, in place of the fog. F5 toggles it.
  --overlay LIST     Start with debug overlays on: a comma-separated list
                     of blocked, sectors and flow, or all. F1, F2 and F3
                     toggle them while running.
  --screenshot PATH  Render offscreen, with no window, and save the view to
                     PATH as a PNG a few frames after start, then exit.
                     Works while the display is locked or asleep.
  --headless N       Run the demo or skirmish to tick N without a window,
                     printing statistics every 300 ticks.";

/// A structure type by its name in lower case with dashes, such as
/// `t1-land-factory`.
fn structure_by_slug(slug: &str) -> Option<sim::StructureTypeId> {
    sim::StructureTypeId::buildable()
        .find(|t| t.def().name.replace(' ', "-").eq_ignore_ascii_case(slug))
}

impl Options {
    fn from_args() -> Result<Self, String> {
        let mut o = Self {
            start_tick: DEFAULT_START_TICK,
            screenshot: None,
            zoom: StartZoom::Strategic,
            headless: None,
            select_radius: None,
            overlays: Overlays::default(),
            play: false,
            focus: Focus::Hotspot,
            distance: 450.0,
            select_engineers: false,
            select_factories: false,
            ghost: None,
            no_hud: false,
            select_radar: false,
            viewpoint: None,
            coverage: false,
            skirmish: None,
        };
        let mut skirmish = false;
        let mut ai: Option<usize> = None;
        let mut difficulty = vec![Difficulty::Normal];
        let mut map_km: Option<u32> = None;
        let mut spectate = false;
        let mut seed = SEED;
        let mut explicit_start = false;
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
            match a.as_str() {
                "--start-tick" => {
                    explicit_start = true;
                    let v = value()?;
                    o.start_tick = v.parse().map_err(|_| format!("bad tick: {v}"))?;
                }
                "--screenshot" => o.screenshot = Some(value()?.into()),
                "--zoom" => {
                    o.zoom = match value()?.as_str() {
                        "strategic" => StartZoom::Strategic,
                        "close" => StartZoom::Close,
                        z => return Err(format!("unknown zoom: {z}")),
                    }
                }
                "--headless" => {
                    let v = value()?;
                    o.headless = Some(v.parse().map_err(|_| format!("bad tick: {v}"))?);
                }
                "--select" => {
                    let v = value()?;
                    o.select_radius = Some(v.parse().map_err(|_| format!("bad radius: {v}"))?);
                }
                "--overlay" => o.overlays = Overlays::parse(&value()?)?,
                "--play" => o.play = true,
                "--focus" => {
                    o.zoom = StartZoom::Close;
                    o.focus = match value()?.as_str() {
                        "base" => Focus::Base,
                        "hotspot" => Focus::Hotspot,
                        f => return Err(format!("unknown focus: {f}")),
                    }
                }
                "--distance" => {
                    let v = value()?;
                    o.distance = v.parse().map_err(|_| format!("bad distance: {v}"))?;
                }
                "--select-engineers" => o.select_engineers = true,
                "--no-hud" => o.no_hud = true,
                "--select-factories" => o.select_factories = true,
                "--select-radar" => o.select_radar = true,
                "--coverage" => o.coverage = true,
                "--viewpoint" => {
                    o.viewpoint = match value()?.as_str() {
                        "all" => None,
                        v => Some(
                            v.parse::<u8>()
                                .ok()
                                .filter(|p| (1..=8).contains(p))
                                .ok_or_else(|| format!("unknown viewpoint: {v}"))?
                                - 1,
                        ),
                    }
                }
                "--ghost" => {
                    let v = value()?;
                    o.ghost = Some(
                        structure_by_slug(&v).ok_or_else(|| format!("unknown structure: {v}"))?,
                    );
                }
                "--skirmish" => skirmish = true,
                "--spectate" => spectate = true,
                "--ai" => {
                    let v = value()?;
                    ai = Some(v.parse().map_err(|_| format!("bad AI count: {v}"))?);
                }
                "--difficulty" => {
                    difficulty = value()?
                        .split(',')
                        .map(|d| Difficulty::parse(d).ok_or_else(|| format!("bad difficulty: {d}")))
                        .collect::<Result<_, _>>()?;
                }
                "--map-km" => {
                    let v = value()?;
                    map_km = Some(match v.as_str() {
                        "10" => 10,
                        "20" => 20,
                        "40" => 40,
                        _ => return Err(format!("map size must be 10, 20 or 40: {v}")),
                    });
                }
                "--seed" => {
                    let v = value()?;
                    seed = v.parse().map_err(|_| format!("bad seed: {v}"))?;
                }
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                _ => return Err(format!("unknown argument: {a}")),
            }
        }
        if spectate || ai.is_some() || map_km.is_some() {
            skirmish = true;
        }
        if skirmish {
            if o.play {
                return Err("--play is for the scripted demo; a skirmish is played".into());
            }
            let (lo, hi, default) = if spectate { (2, 8, 2) } else { (1, 7, 1) };
            let ai = ai.unwrap_or(default);
            if !(lo..=hi).contains(&ai) {
                return Err(format!("--ai must be {lo} to {hi}"));
            }
            let players = ai + usize::from(!spectate);
            o.skirmish = Some(Skirmish {
                ai,
                difficulty,
                map_km: map_km.unwrap_or(if players > 2 { 20 } else { 10 }),
                spectate,
                seed,
            });
            if !explicit_start {
                o.start_tick = 0;
            }
            if !spectate {
                o.viewpoint = Some(0);
            }
            return Ok(o);
        }
        if o.play && !explicit_start {
            o.start_tick = 0;
        }
        if o.play {
            o.viewpoint = Some(0);
        }
        Ok(o)
    }
}

/// Who plays a side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerKind {
    Human,
    Ai(Difficulty),
    /// The scripted demo's driver.
    Scripted,
}

/// What issues the non-human players' commands.
pub enum Driver {
    Demo(Box<Demo>),
    Ai(AiDriver),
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
}

impl Game {
    fn with_driver(sim: Sim, players: usize, driver: Driver, kinds: Vec<PlayerKind>) -> Self {
        Self {
            sim,
            players,
            driver,
            kinds,
            survey: Survey::new(players),
            last_tick: Duration::ZERO,
            last_driver: Duration::ZERO,
            recent_ticks: VecDeque::with_capacity(TICK_TIME_WINDOW),
            recent_phases: VecDeque::with_capacity(TICK_TIME_WINDOW),
        }
    }

    /// The scripted demo, with both sides scripted.
    fn demo() -> Self {
        let (map, info) = generate_skirmish_map(SEED, MAP_SAMPLES, demo::PLAYERS);
        let map = Arc::new(map);
        let demo = Demo::new(SEED, map.extent(), &info);
        let sim = Sim::new_match(SEED, map, Arc::new(info), demo::PLAYERS);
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

    pub fn player_kind(&self, p: u8) -> PlayerKind {
        self.kinds
            .get(usize::from(p))
            .copied()
            .unwrap_or(PlayerKind::Scripted)
    }

    /// The HUD's title.
    pub fn title(&self, control: Option<u8>) -> String {
        match (&self.driver, control) {
            (Driver::Demo(_), Some(_)) => "Strategos - blue against the scripted red player".into(),
            (Driver::Demo(_), None) => "Strategos - scripted demo".into(),
            (Driver::Ai(_), Some(_)) => format!(
                "Strategos - skirmish against {} AI player{}",
                self.players - 1,
                if self.players > 2 { "s" } else { "" }
            ),
            (Driver::Ai(_), None) => format!("Strategos - {} AI players", self.players),
        }
    }

    /// Waves a scripted player has launched.
    pub fn waves(&self, p: usize) -> Option<u32> {
        match &self.driver {
            Driver::Demo(d) => d.stats.waves.get(p).copied(),
            Driver::Ai(_) => None,
        }
    }

    pub fn driver_name(&self) -> &'static str {
        match self.driver {
            Driver::Demo(_) => "demo driver",
            Driver::Ai(_) => "AI driver",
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
        }
        self.last_driver = t.elapsed();
        let t = Instant::now();
        self.sim.tick();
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

/// Converts a simulation point (z up, y north) to Bevy's frame (y up,
/// -z north).
pub fn to_world(p: sim::Vec3) -> Vec3 {
    Vec3::new(p.x, p.z, -p.y)
}

/// The simulation ground point under a Bevy point.
pub fn to_ground(p: Vec3) -> sim::Vec2 {
    sim::Vec2::new(p.x, -p.z)
}

fn main() -> AppExit {
    let options = match Options::from_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    let t = Instant::now();
    // The script plays both sides through any fast-forward; with `--play`
    // the viewer then takes blue over.
    let mut game = match &options.skirmish {
        Some(setup) => Game::skirmish(setup),
        None => Game::demo(),
    };
    let samples = game.sim.heightmap().cols();
    println!(
        "map: {samples} × {samples} samples, {} players, in {:.2?}",
        game.players,
        t.elapsed()
    );
    if let Some(end) = options.headless {
        run_headless(&mut game, end);
        return AppExit::Success;
    }
    let t = Instant::now();
    while game.sim.current_tick() < options.start_tick {
        game.step();
    }
    let units = game.sim.units().len();
    println!(
        "fast-forward: {} ticks in {:.2?}, {units} units",
        options.start_tick,
        t.elapsed()
    );
    game.recent_ticks.clear();
    game.recent_phases.clear();
    if let Driver::Demo(d) = &mut game.driver {
        d.scripted[0] = !options.play;
    }
    let control = ui::Control {
        player: match (&options.skirmish, options.play) {
            (Some(s), _) => (!s.spectate).then_some(0),
            (None, play) => play.then_some(0),
        },
        players: game.players,
    };

    let mut app = App::new();
    // `--screenshot` renders the camera into an image instead of a window,
    // so it works without a display. Winit is left out, and a plain loop
    // runs the schedule at 60 Hz.
    let plugins = if options.screenshot.is_some() {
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
                title: "Strategos".into(),
                resolution: WindowResolution::new(VIEW_SIZE.x, VIEW_SIZE.y),
                ..default()
            }),
            ..default()
        })
    };
    app.add_plugins((plugins, FrameTimeDiagnosticsPlugin::default()));
    if options.screenshot.is_some() {
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
    }
    app.insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.11)))
        .insert_resource(Time::<Fixed>::from_hz(f64::from(sim::TICK_RATE_HZ)))
        .insert_resource(game)
        .insert_resource(options.clone())
        .insert_resource(options.overlays)
        .insert_resource(control)
        .insert_resource(intel::Viewpoint(options.viewpoint))
        .insert_resource(intel::Coverage(options.coverage))
        .add_systems(FixedUpdate, run_tick)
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
        ));
    if options.screenshot.is_some() {
        app.add_systems(Update, take_screenshot);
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

fn run_tick(mut game: ResMut<Game>) {
    game.step();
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
