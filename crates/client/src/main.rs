//! Strategos viewer: a minimal Bevy client that drives the simulation at
//! 10 Hz and shows a scripted two-player match.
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
mod terrain;
mod ui;
mod view;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::window::{ExitCondition, WindowResolution};
use bevy::winit::WinitPlugin;
use sim::{PhaseTimings, Sim, generate_skirmish_map};

use crate::demo::Demo;
use crate::overlay::Overlays;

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
Usage: client [--play] [--start-tick N] [--zoom strategic|close]
              [--focus base|hotspot] [--distance METRES] [--select METRES]
              [--select-engineers] [--select-factories] [--select-radar]
              [--ghost TYPE] [--no-hud] [--viewpoint all|1|2] [--coverage]
              [--overlay LIST] [--screenshot PATH]
       client --headless N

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
  --headless N       Run the demo to tick N without a window, printing
                     statistics every 300 ticks.";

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
        };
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
                        "1" => Some(0),
                        "2" => Some(1),
                        v => return Err(format!("unknown viewpoint: {v}")),
                    }
                }
                "--ghost" => {
                    let v = value()?;
                    o.ghost = Some(
                        structure_by_slug(&v).ok_or_else(|| format!("unknown structure: {v}"))?,
                    );
                }
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                _ => return Err(format!("unknown argument: {a}")),
            }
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

/// The simulation, its scripted players and tick timings.
#[derive(Resource)]
pub struct Game {
    pub sim: Sim,
    pub demo: Demo,
    pub last_tick: Duration,
    pub last_demo: Duration,
    recent_ticks: VecDeque<Duration>,
    recent_phases: VecDeque<PhaseTimings>,
}

impl Game {
    /// A match with both sides scripted.
    fn new() -> Self {
        let (map, info) = generate_skirmish_map(SEED, MAP_SAMPLES, demo::PLAYERS);
        let map = Arc::new(map);
        let demo = Demo::new(SEED, map.extent(), &info);
        Self {
            sim: Sim::new_match(SEED, map, Arc::new(info), demo::PLAYERS),
            demo,
            last_tick: Duration::ZERO,
            last_demo: Duration::ZERO,
            recent_ticks: VecDeque::with_capacity(TICK_TIME_WINDOW),
            recent_phases: VecDeque::with_capacity(TICK_TIME_WINDOW),
        }
    }

    /// Lets the scripted players issue this tick's commands, then runs it.
    pub fn step(&mut self) {
        let t = Instant::now();
        self.demo.issue(&mut self.sim);
        self.last_demo = t.elapsed();
        let t = Instant::now();
        self.sim.tick();
        self.last_tick = t.elapsed();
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
    let mut game = Game::new();
    println!(
        "map: {MAP_SAMPLES} × {MAP_SAMPLES} samples in {:.2?}",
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
    game.demo.scripted[0] = !options.play;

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
        .insert_resource(ui::Control {
            player: options.play.then_some(0),
        })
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
    while game.sim.current_tick() < end {
        game.step();
        let tick = game.sim.current_tick();
        if tick.is_multiple_of(300) || tick == end {
            let s = &game.demo.stats;
            let p = game.sim.projectiles();
            let long = p
                .weapons()
                .iter()
                .filter(|w| w.def().range > sim::unit_types::LONG_RANGE_M)
                .count();
            println!(
                "tick {tick:5}: in contact {}, lost {:?}, waves {:?}, wrecks {}, \
                 {long} long shells, mean tick {:.2?}",
                s.in_contact,
                s.losses,
                s.waves,
                game.sim.wrecks().len(),
                game.mean_tick()
            );
            #[allow(clippy::needless_range_loop)]
            for p in 0..demo::PLAYERS {
                let e = game.sim.economy().player(p as u8).expect("demo player");
                println!(
                    "  p{p}: T{} mass {:.0}/{:.0} +{:.1} -{:.1}/s, energy {:.0}/{:.0} +{:.0} -{:.0}/s, \
                     eff {:.2}, {} units, {} structures",
                    s.tier[p],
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
