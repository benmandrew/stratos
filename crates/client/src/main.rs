//! Stratos viewer: a minimal Bevy client that drives the simulation at
//! 10 Hz. It shows a scripted two-player match, or runs a skirmish
//! against AI players. It records every match to a replay file, plays
//! replays back, and saves and loads games.
//!
//! Run with `cargo run --release -p client`. Pass `--help` for options.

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
mod overlay;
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
    Controller, Divergence, Faction, MapSpec, PhaseTimings, Playback, Recorder, Replay, SaveInfo,
    Sim, generate_skirmish_map,
};

use crate::demo::{Demo, DemoStats};
use crate::overlay::Overlays;
use crate::recording::RecordTo;
use crate::survey::Survey;

/// Match seed for the terrain, the simulation and the demo driver.
pub const SEED: u64 = 0x5EED_0002;
/// A 10 km test map at 10 m spacing.
pub const MAP_SAMPLES: u32 = 1_001;
/// Default fast-forward for the spectator demo: 35 minutes of game time,
/// when both sides have shields and long-range guns and their armies meet
/// in the middle of the map.
const DEFAULT_START_TICK: u32 = 21_000;
/// Where `--battle` starts: 15 seconds in, with the forces engaged.
const BATTLE_START_TICK: u32 = 150;
/// Ticks kept for the mean tick time in the HUD.
const TICK_TIME_WINDOW: usize = 100;
/// Frames to wait before taking a `--screenshot`.
const SCREENSHOT_DELAY_FRAMES: u32 = 30;
/// The file F6 saves to and F9 loads from.
pub const QUICKSAVE: &str = "saves/quick.save";
/// Ticks between writes of the replay being recorded, so a crash loses
/// at most a minute of it.
const RECORD_WRITE_TICKS: u32 = 600;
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
    /// The debug HUD's starting detail; `None` for the default: the
    /// summary when spectating, hidden in play.
    pub hud: Option<hud::HudMode>,
    /// Start with player 1's radar structures selected.
    pub select_radar: bool,
    /// Whose intel the spectator demo starts with: `None` for
    /// all-seeing.
    pub viewpoint: Option<u8>,
    /// Start with the coverage map in place of the fog.
    pub coverage: bool,
    /// A skirmish against AI players instead of the scripted demo.
    pub skirmish: Option<Skirmish>,
    /// Where to record the match; `None` records nothing.
    pub record: Option<RecordTo>,
    /// Play this replay back instead of running a match.
    pub replay: Option<PathBuf>,
    /// Continue the game in this save.
    pub load: Option<PathBuf>,
    /// With `--headless`, save the game here at the end.
    pub save: Option<PathBuf>,
    /// Show the `--battle` scene: 16,000 units fighting.
    pub battle: bool,
    /// Show a model gallery instead of a match.
    pub gallery: Option<gallery::GallerySet>,
    /// Write the faction samples' meshes to this folder and exit.
    pub export_samples: Option<PathBuf>,
    /// Render this many frames offscreen and report frame times.
    pub frame_bench: Option<u32>,
    /// Keep the simulation running while the frame bench measures.
    pub frame_bench_live: bool,
    /// Flip the zoom this many times while the frame bench measures.
    pub zoom_bench: Option<u32>,
    /// Start with the key help shown.
    pub show_keys: bool,
    /// Show this type's stats over the command panel, as when hovering
    /// its button.
    pub tooltip: Option<ui::TipType>,
    /// Keep showing a marker of each order kind and an alert round the
    /// centre of the view.
    pub show_markers: bool,
    /// Where sound goes. Offscreen runs use a null sink instead of the
    /// device.
    pub sound: audio::Sink,
    /// Start with sound off.
    pub mute: bool,
    /// Master volume, 0 to 1.
    pub volume: f32,
    /// Lighting effects turned off.
    pub without: lighting::Without,
}

/// A skirmish's setup.
#[derive(Clone, Debug)]
pub struct Skirmish {
    /// AI players, 1 to 7, or 2 to 8 when spectating.
    pub ai: usize,
    /// Each AI player's difficulty, in order; the last repeats.
    pub difficulty: Vec<Difficulty>,
    /// Each player's faction, from player 1; the last repeats, and an
    /// empty list is all Bastion.
    pub factions: Vec<Faction>,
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
Usage: client [--skirmish [--ai N] [--difficulty LIST]
               [--factions LIST] [--map-km K] [--spectate] [--seed S]]
              [--play] [--start-tick N] [--zoom strategic|close]
              [--focus base|hotspot] [--distance METRES] [--select METRES]
              [--select-engineers] [--select-factories] [--select-radar]
              [--ghost TYPE] [--hud MODE] [--viewpoint all|1|2] [--coverage]
              [--overlay LIST] [--screenshot PATH] [--show-keys]
              [--tooltip TYPE] [--show-markers]
              [--record PATH | --no-record] [--load PATH]
       client --replay PATH [--start-tick N] [view options]
       client --headless N [--record PATH] [--save PATH]
       client --battle | --gallery units|structures|instanced|factions [view options]
              [--frame-bench N | --frame-bench-live N]
       Sound, with any of the above: [--mute | --no-audio] [--volume PCT]
       Lighting, with any of the above: [--without LIST]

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
  --factions LIST    Each player's faction in a skirmish, comma-separated,
                     from player 1 on: bastion (the default), brood or
                     lattice. The last one repeats.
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
                     (default 21000, 35 minutes of game time; 0 with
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
  --select-factories Start with blue's land factories, or nests, selected.
  --select-radar     Start with blue's radar structures selected, showing
                     their ranges.
  --ghost TYPE       Start placing a structure, such as t1-land-factory or
                     t1-energy-generator, with its ghost at the centre of
                     the view.
  --hud MODE         Start with the debug HUD off, showing a summary of
                     each player, or in detail with timings and counts.
                     The default is summary when spectating and off in
                     play; F4 steps through the three. --no-hud is
                     --hud off.
  --viewpoint WHO    Spectate through player 1's or player 2's intel, or
                     all-seeing (the default). V cycles them while running.
  --coverage         Start with the coverage map, vision in green and radar
                     in blue, in place of the fog. F5 toggles it.
  --overlay LIST     Start with debug overlays on: a comma-separated list
                     of blocked, sectors and flow, or all. F1, F2 and F3
                     toggle them while running.
  --show-keys        Start with the key help shown (? toggles it).
  --tooltip TYPE     Show a type's stats, as when hovering its button: a
                     unit such as light-tank or a structure such as
                     t1-land-factory.
  --show-markers     Keep showing a marker of each kind of order and an
                     alert round the centre of the view, for screenshots.
  --screenshot PATH  Render offscreen, with no window, and save the view to
                     PATH as a PNG a few frames after start, then exit.
                     Works while the display is locked or asleep. The clock
                     runs at 60 frames a second whatever the machine's load.
  --headless N       Run the demo or skirmish to tick N without a window,
                     printing statistics every 300 ticks.
  --record PATH      Record the match to PATH. By default a window records
                     each match to a new file, replays/YYYYMMDD-HHMMSS.replay
                     (UTC start time), copied to replays/latest.replay, and
                     keeps the newest 50; --screenshot and --headless record
                     nothing. The file is rewritten every game minute, at
                     the end of the match and on exit.
  --no-record        Record nothing.
  --replay PATH      Play a replay back: no AI or script runs, and each
                     tick's hash is checked against the recording. Space
                     pauses, +/- change speed, [ and ] seek 30 s, Home
                     restarts, End skips to the end. With --start-tick N
                     it starts at tick N.
  --load PATH        Continue the game in a save. F6 saves to
                     saves/quick.save while running, and F9 loads it.
  --save PATH        With --headless, save the game to PATH at the end.
  --battle           Two forces of 8,000 units fighting on the demo map,
                     from 15 s in, seen close up over the fighting.
  --gallery SET      Every unit model, or every structure model, in a
                     labelled grid in rotating team colours. SET is units
                     or structures. SET instanced draws 16,000 moving
                     units through the instanced render path instead, as
                     icons past the strategic zoom distance. SET factions
                     drives sample models of the three factions in circles.
  --export-samples DIR
                     Write the sample models, their rigs and the texture
                     atlas to DIR for other viewers, and exit.
  --frame-bench N    Render N frames offscreen as fast as possible after a
                     warm-up, then print the mean and worst frame times.
                     The simulation is paused while frames are timed.
  --frame-bench-live N
                     As --frame-bench, with the simulation running.
  --zoom-bench N     As --frame-bench, flipping the zoom across the
                     strategic threshold N times, and print the slowest
                     frame after each switch. Fails if a pipeline compiles
                     on a switch. After --frame-bench-live, the simulation
                     keeps running.
  --mute             Start with sound off. M turns it on and off while
                     running, and PageUp and PageDown change the volume.
  --no-audio         Open no sound device and mix no sound. Offscreen runs
                     (--screenshot, --frame-bench) never open a device:
                     they mix into a null sink.
  --volume PCT       Master volume, 0 to 100 (default 70).
  --without LIST     Turn lighting effects off, for comparison: a
                     comma-separated list of shadows, terrain-shadow,
                     openness, sky, occlusion, contact, bloom, grading,
                     haze, valley-fog, clouds and soft-particles.";

/// A structure type by its name in lower case with dashes, such as
/// `t1-land-factory`.
fn structure_by_slug(slug: &str) -> Option<sim::StructureTypeId> {
    sim::StructureTypeId::buildable()
        .find(|t| t.def().name.replace(' ', "-").eq_ignore_ascii_case(slug))
}

impl Options {
    /// Whether the view renders into an image instead of a window.
    pub fn offscreen(&self) -> bool {
        self.screenshot.is_some() || self.frame_bench.is_some()
    }

    fn from_args() -> Result<Self, String> {
        Self::from_args_iter(std::env::args().skip(1))
    }

    /// Options from command-line arguments, without the program name.
    fn from_args_iter<S: Into<String>>(args: impl IntoIterator<Item = S>) -> Result<Self, String> {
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
            hud: None,
            select_radar: false,
            viewpoint: None,
            coverage: false,
            skirmish: None,
            record: None,
            replay: None,
            load: None,
            save: None,
            battle: false,
            gallery: None,
            export_samples: None,
            frame_bench: None,
            frame_bench_live: false,
            zoom_bench: None,
            show_keys: false,
            tooltip: None,
            show_markers: false,
            sound: audio::Sink::Device,
            mute: false,
            volume: 0.7,
            without: lighting::Without::default(),
        };
        let mut no_record = false;
        let mut skirmish = false;
        let mut ai: Option<usize> = None;
        let mut difficulty = vec![Difficulty::Normal];
        let mut factions = Vec::new();
        let mut map_km: Option<u32> = None;
        let mut spectate = false;
        let mut seed = SEED;
        let mut explicit_start = false;
        let mut explicit_distance = false;
        let mut args = args.into_iter().map(Into::into);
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
                    explicit_distance = true;
                    let v = value()?;
                    o.distance = v.parse().map_err(|_| format!("bad distance: {v}"))?;
                }
                "--select-engineers" => o.select_engineers = true,
                "--show-keys" => o.show_keys = true,
                "--show-markers" => o.show_markers = true,
                "--tooltip" => {
                    let v = value()?;
                    o.tooltip =
                        Some(ui::TipType::parse(&v).ok_or_else(|| format!("unknown type: {v}"))?);
                }
                "--no-hud" => o.hud = Some(hud::HudMode::Off),
                "--hud" => {
                    let v = value()?;
                    o.hud =
                        Some(hud::HudMode::parse(&v).ok_or_else(|| format!("bad HUD mode: {v}"))?);
                }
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
                "--factions" => {
                    let v = value()?;
                    factions =
                        Faction::parse_list(&v).ok_or_else(|| format!("bad factions: {v}"))?;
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
                "--record" => o.record = Some(RecordTo::File(value()?.into())),
                "--no-record" => no_record = true,
                "--replay" => o.replay = Some(value()?.into()),
                "--load" => o.load = Some(value()?.into()),
                "--save" => o.save = Some(value()?.into()),
                "--battle" => o.battle = true,
                "--export-samples" => o.export_samples = Some(value()?.into()),
                "--gallery" => {
                    o.gallery = Some(match value()?.as_str() {
                        "units" => gallery::GallerySet::Units,
                        "structures" => gallery::GallerySet::Structures,
                        "instanced" => gallery::GallerySet::Instanced,
                        "factions" => gallery::GallerySet::Factions,
                        v => {
                            return Err(format!(
                                "bad gallery: {v}; use units, structures, instanced or factions"
                            ));
                        }
                    });
                }
                "--frame-bench" | "--frame-bench-live" => {
                    o.frame_bench_live = a == "--frame-bench-live";
                    let v = value()?;
                    o.frame_bench = Some(v.parse().map_err(|_| format!("bad frame count: {v}"))?);
                }
                "--zoom-bench" => {
                    let v = value()?;
                    let n: u32 = v.parse().map_err(|_| format!("bad switch count: {v}"))?;
                    o.zoom_bench = Some(n);
                    o.frame_bench = Some(n * frame_bench::SWITCH_EVERY as u32);
                }
                "--mute" => o.mute = true,
                "--without" => {
                    let v = value()?;
                    o.without = o.without.and(lighting::Without::parse(&v)?);
                }
                "--no-audio" => o.sound = audio::Sink::Off,
                "--volume" => {
                    let v = value()?;
                    let pct: f32 = v
                        .parse()
                        .ok()
                        .filter(|p| (0.0..=100.0).contains(p))
                        .ok_or_else(|| format!("bad volume: {v}; use 0 to 100"))?;
                    o.volume = pct / 100.0;
                }
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                _ => return Err(format!("unknown argument: {a}")),
            }
        }
        if o.save.is_some() && o.headless.is_none() {
            return Err("--save needs --headless; F6 saves while running".into());
        }
        if o.battle || o.gallery.is_some() {
            if skirmish || o.play || o.replay.is_some() || o.load.is_some() {
                return Err("--battle and --gallery set up their own scene".into());
            }
            if !explicit_start {
                o.start_tick = if o.battle { BATTLE_START_TICK } else { 0 };
            }
            if o.zoom == StartZoom::Strategic {
                o.zoom = StartZoom::Close;
            }
            if let Some(set) = o.gallery
                && !explicit_distance
            {
                o.distance = gallery::camera_distance(set);
            }
            no_record = true;
        }
        if no_record {
            o.record = None;
        } else if o.record.is_none() && !o.offscreen() && o.headless.is_none() {
            o.record = Some(RecordTo::default_folder());
        }
        if spectate || ai.is_some() || map_km.is_some() || !factions.is_empty() {
            skirmish = true;
        }
        if o.replay.is_some() || o.load.is_some() {
            if skirmish || o.play {
                return Err("--replay and --load set up the match themselves".into());
            }
            if o.replay.is_some() && o.load.is_some() {
                return Err("--replay and --load cannot be combined".into());
            }
            if o.replay.is_some() {
                // A replay records nothing.
                o.record = None;
            }
            if !explicit_start {
                o.start_tick = 0;
            }
            return Ok(o);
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
            if factions.len() > players {
                return Err("--factions names more factions than players".into());
            }
            o.skirmish = Some(Skirmish {
                ai,
                difficulty,
                factions,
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
    let options = match Options::from_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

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
    // The script plays both sides through any fast-forward; with `--play`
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
    // `--screenshot` renders the camera into an image instead of a window,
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
        assert!(Options::from_args_iter(["--factions", "vanguard"]).is_err());
        let three = Options::from_args_iter(["--factions", "brood,brood,brood"]);
        assert!(three.is_err(), "two players by default");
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
