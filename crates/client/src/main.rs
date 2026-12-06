//! Strategos viewer: a minimal Bevy client that drives the simulation at
//! 10 Hz and shows a scripted two-player match.
//!
//! Run with `cargo run --release -p client`. Pass `--help` for options.

#![forbid(unsafe_code)]

mod camera;
mod demo;
mod fx;
mod hud;
mod overlay;
mod select;
mod terrain;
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
use sim::{Heightmap, PhaseTimings, Sim};

use crate::demo::Demo;
use crate::overlay::Overlays;

/// Match seed for the terrain, the simulation and the demo driver.
const SEED: u64 = 0x5EED_0002;
/// A 10 km test map at 10 m spacing.
const MAP_SAMPLES: u32 = 1_001;
/// Default fast-forward: 5 minutes of game time.
const DEFAULT_START_TICK: u32 = 3_000;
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
}

const USAGE: &str = "\
Usage: client [--start-tick N] [--zoom strategic|close] [--select METRES]
              [--overlay LIST] [--screenshot PATH]
       client --headless N

  --start-tick N     Fast-forward the demo to tick N before showing it
                     (default 3000, 5 minutes of game time).
  --zoom MODE        Start the camera over the whole map (strategic, the
                     default) or close to the ground over the fighting.
  --select METRES    Start with every unit within METRES of the centre of
                     the view selected.
  --overlay LIST     Start with debug overlays on: a comma-separated list
                     of blocked, sectors and flow, or all. F1, F2 and F3
                     toggle them while running.
  --screenshot PATH  Render offscreen, with no window, and save the view to
                     PATH as a PNG a few frames after start, then exit.
                     Works while the display is locked or asleep.
  --headless N       Run the demo to tick N without a window, printing
                     statistics every 300 ticks.";

impl Options {
    fn from_args() -> Result<Self, String> {
        let mut o = Self {
            start_tick: DEFAULT_START_TICK,
            screenshot: None,
            zoom: StartZoom::Strategic,
            headless: None,
            select_radius: None,
            overlays: Overlays::default(),
        };
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
            match a.as_str() {
                "--start-tick" => {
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
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                _ => return Err(format!("unknown argument: {a}")),
            }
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
    fn new() -> Self {
        let map = Arc::new(Heightmap::generate_test_map(SEED, MAP_SAMPLES, MAP_SAMPLES));
        let demo = Demo::new(SEED, map.extent());
        Self {
            sim: Sim::new(SEED, map),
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
        .add_systems(FixedUpdate, run_tick)
        .add_plugins((
            terrain::TerrainPlugin,
            camera::CameraPlugin,
            view::ViewPlugin,
            select::SelectPlugin,
            overlay::OverlayPlugin,
            hud::HudPlugin,
            fx::FxPlugin,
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
            let units = game.sim.units();
            let mut counts = [0; demo::PLAYERS];
            let mut field = [0; demo::PLAYERS];
            for (i, &o) in units.owners().iter().enumerate() {
                let p = usize::from(o);
                counts[p] += 1;
                let base = game.demo.players[p].base;
                if (units.positions()[i].xy() - base).length() > 2_500.0 {
                    field[p] += 1;
                }
            }
            let s = &game.demo.stats;
            println!(
                "tick {tick:5}: units {counts:?}, in field {field:?}, in contact {}, \
                 lost {:?}, waves {:?}, projectiles {}, wrecks {}, mean tick {:.2?}",
                s.in_contact,
                s.losses,
                s.waves,
                game.sim.projectiles().len(),
                game.sim.wrecks().len(),
                game.mean_tick()
            );
        }
    }
    println!(
        "{end} ticks in {:.2?}, state hash {:016x}",
        t.elapsed(),
        game.sim.state_hash()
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
