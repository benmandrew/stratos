//! The command line, and the options it gives the rest of the client.
//!
//! Players get `play` (also the default), `watch`, `replay` and `load`.
//! Everything for tests, screenshots and measurements is under `dev`.
//! Each command takes only the options that mean something for it, so
//! most wrong combinations cannot be written, and the others are errors.

use std::ffi::OsString;
use std::path::PathBuf;

use ai::Difficulty;
use bevy::prelude::Resource;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use sim::Faction;

use crate::gallery::GallerySet;
use crate::overlay::Overlays;
use crate::recording::RecordTo;
use crate::{SEED, audio, frame_bench, gallery, hud, lighting, ui};

/// Default fast-forward for the spectator demo: 35 minutes of game time,
/// when both sides have shields and long-range guns and their armies meet
/// in the middle of the map.
const DEMO_START_TICK: u32 = 21_000;
/// Where the battle scene starts: 15 seconds in, with the forces engaged.
const BATTLE_START_TICK: u32 = 150;

/// Stratos, a real-time strategy game against AI opponents.
///
/// Without a command, plays a skirmish: `client --ai 3` is `client play
/// --ai 3`.
#[derive(Parser, Debug)]
#[command(name = "client", args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    play: MatchArgs,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Play blue (player 1) against AI players on a generated map [default]
    Play(MatchArgs),
    /// Watch AI players fight each other
    Watch(MatchArgs),
    /// Play a replay back
    ///
    /// No AI or script runs, and each tick's hash is checked against the
    /// recording. Space pauses, +/- change speed, [ and ] seek 30 s, Home
    /// restarts, and End skips to the end.
    Replay {
        /// The replay file, such as replays/latest.replay
        path: PathBuf,
        /// Start at this tick (10 a second)
        #[arg(long, value_name = "N", default_value_t = 0)]
        start_tick: u32,
        #[command(flatten)]
        sound: SoundArgs,
    },
    /// Continue a saved game
    ///
    /// F6 saves to saves/quick.save while running, and F9 loads it.
    Load {
        /// The save file, such as saves/quick.save
        path: PathBuf,
        #[command(flatten)]
        record: RecordArgs,
        #[command(flatten)]
        sound: SoundArgs,
    },
    /// Tools for development: screenshots, benchmarks and headless runs
    #[command(subcommand)]
    Dev(Dev),
}

#[derive(Subcommand, Debug)]
enum Dev {
    /// Open a window on any scene, with any starting view
    View {
        #[command(flatten)]
        scene: SceneArgs,
        #[command(flatten)]
        view: ViewArgs,
        #[command(flatten)]
        record: RecordArgs,
        #[command(flatten)]
        sound: SoundArgs,
        /// Open no sound device and mix no sound
        #[arg(long)]
        no_audio: bool,
    },
    /// Save a picture of a scene as a PNG, without a window
    ///
    /// Works while the display is locked or asleep. The clock runs at 60
    /// frames a second whatever the machine's load, so the same options
    /// give the same picture.
    Shot {
        /// The PNG file to write
        path: PathBuf,
        #[command(flatten)]
        scene: SceneArgs,
        #[command(flatten)]
        view: ViewArgs,
    },
    /// Time frames, rendered offscreen as fast as possible
    ///
    /// Prints the mean and worst frame times after a warm-up. The
    /// simulation is paused while frames are timed, unless --live is given.
    Bench {
        /// Frames to time, or zoom switches with --flip-zoom
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        n: u32,
        /// Keep the simulation running
        #[arg(long)]
        live: bool,
        /// Flip the zoom across the strategic threshold N times
        ///
        /// Prints the slowest frame after each switch, and fails if a
        /// pipeline compiles on a switch.
        #[arg(long)]
        flip_zoom: bool,
        #[command(flatten)]
        scene: SceneArgs,
        #[command(flatten)]
        view: ViewArgs,
        /// Mix no sound, in place of mixing into a null sink
        #[arg(long)]
        no_audio: bool,
    },
    /// Run a scene to a tick without drawing it, printing statistics
    Run {
        /// The tick to stop at (10 a second)
        tick: u32,
        #[command(flatten)]
        scene: SceneArgs,
        /// Record the match to this file
        #[arg(long, value_name = "PATH")]
        record: Option<PathBuf>,
        /// Save the game to this file at the end
        #[arg(long, value_name = "PATH")]
        save: Option<PathBuf>,
    },
    /// Write every model, its rig and the texture atlas to a folder
    ///
    /// The models are one JSON file for each faction.
    ExportSamples {
        /// The folder to write to
        dir: PathBuf,
    },
}

#[derive(Args, Debug)]
struct MatchArgs {
    #[command(flatten)]
    setup: SetupArgs,
    #[command(flatten)]
    record: RecordArgs,
    #[command(flatten)]
    sound: SoundArgs,
}

/// A skirmish's players and map.
#[derive(Args, Debug, Default)]
#[command(next_help_heading = "Match")]
struct SetupArgs {
    /// AI players: 1 to 7 (default 1), or 2 to 8 when watching (default 2)
    #[arg(long, value_name = "N")]
    ai: Option<usize>,
    /// Each AI player's difficulty: easy, normal (the default) or hard
    ///
    /// Comma-separated; the last one repeats. Easy has 0.8x income and
    /// reacts in 2 s, normal 1x and 1 s, hard 1.5x and 0.5 s.
    #[arg(long, value_name = "LIST", value_delimiter = ',', value_parser = parse_difficulty)]
    difficulty: Vec<Difficulty>,
    /// Each player's faction: bastion (the default), brood or lattice
    ///
    /// Comma-separated, from player 1 on; the last one repeats.
    #[arg(long, value_name = "LIST", value_delimiter = ',', value_parser = parse_faction)]
    factions: Vec<Faction>,
    /// Map size in kilometres (default 10 for two players, otherwise 20)
    #[arg(long, value_name = "K", value_parser = PossibleValuesParser::new(["10", "20", "40"])
        .map(|s| s.parse::<u32>().expect("a listed size")))]
    map_km: Option<u32>,
    /// Seed for the map and the match (default fixed)
    #[arg(long, value_name = "S")]
    seed: Option<u64>,
}

#[derive(Args, Debug, Default)]
#[command(next_help_heading = "Recording")]
struct RecordArgs {
    /// Record the match to this file
    ///
    /// By default each match is recorded to a new file,
    /// replays/YYYYMMDD-HHMMSS.replay (UTC start time), copied to
    /// replays/latest.replay, and the newest 50 are kept. The file is
    /// rewritten every game minute, at the end of the match and on exit.
    #[arg(long, value_name = "PATH", conflicts_with = "no_record")]
    record: Option<PathBuf>,
    /// Record nothing
    #[arg(long)]
    no_record: bool,
}

#[derive(Args, Debug)]
#[command(next_help_heading = "Sound")]
struct SoundArgs {
    /// Start with sound off; M turns it on and off
    #[arg(long)]
    mute: bool,
    /// Master volume, 0 to 100; PageUp and PageDown change it
    #[arg(long, value_name = "PCT", default_value = "70", value_parser = parse_volume)]
    volume: f32,
}

/// What a development command shows.
#[derive(Args, Debug, Default)]
#[command(next_help_heading = "Scene")]
struct SceneArgs {
    /// The scene (default demo)
    #[arg(long, value_enum, conflicts_with_all = ["replay", "load"])]
    scene: Option<Scene>,
    /// Show one faction's models, with gallery-units or gallery-structures
    #[arg(long, value_name = "NAME", value_parser = parse_faction)]
    faction: Option<Faction>,
    /// Show this replay instead
    #[arg(long, value_name = "PATH", conflicts_with = "load")]
    replay: Option<PathBuf>,
    /// Show the game in this save instead
    #[arg(long, value_name = "PATH")]
    load: Option<PathBuf>,
    #[command(flatten)]
    setup: SetupArgs,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scene {
    /// The scripted two-player match, as a spectator
    #[default]
    Demo,
    /// Blue against the scripted red; the script plays blue until --start-tick
    PlayDemo,
    /// As `client play`, with the match options
    Skirmish,
    /// As `client watch`, with the match options
    Watch,
    /// Two forces of 8,000 units fighting on the demo map
    Battle,
    /// Every unit model, in rotating team colours
    GalleryUnits,
    /// Every structure model, in rotating team colours
    GalleryStructures,
    /// 16,000 moving units through the instanced render path
    GalleryInstanced,
    /// Sample models of the three factions, driving in circles
    GalleryFactions,
    /// Track marks, dust, fires, smoke columns, debris, and recoil
    GalleryEffects,
}

impl Scene {
    /// The models it shows, or those of one faction.
    fn gallery(self, faction: Option<Faction>) -> Option<GallerySet> {
        match self {
            Self::GalleryUnits => Some(GallerySet::Units(faction)),
            Self::GalleryStructures => Some(GallerySet::Structures(faction)),
            Self::GalleryInstanced => Some(GallerySet::Instanced),
            Self::GalleryFactions => Some(GallerySet::Factions),
            Self::GalleryEffects => Some(GallerySet::Effects),
            _ => None,
        }
    }

    /// Whether the viewer plays blue, and so sees blue's intel.
    fn played(self) -> bool {
        matches!(self, Self::PlayDemo | Self::Skirmish)
    }
}

/// The starting view.
#[derive(Args, Debug, Default)]
#[command(next_help_heading = "Starting view")]
struct ViewArgs {
    /// Fast-forward to this tick (default 21000 for demo, 150 for battle,
    /// otherwise 0)
    #[arg(long, value_name = "N")]
    start_tick: Option<u32>,
    /// Start over the whole map or close to the ground
    ///
    /// The default is close for the battle, the galleries and with --focus
    /// or --distance, otherwise strategic.
    #[arg(long, value_enum)]
    zoom: Option<StartZoom>,
    /// What a close start looks at (default hotspot)
    #[arg(long, value_enum)]
    focus: Option<Focus>,
    /// Camera distance for a close start (default 450, or to fit a gallery)
    #[arg(long, value_name = "METRES", value_parser = parse_metres)]
    distance: Option<f32>,
    /// Select blue's engineers, factories or radar, or every unit within
    /// this many metres of the centre of the view
    #[arg(long, value_name = "engineers|factories|radar|METRES", value_parser = parse_select)]
    select: Option<Select>,
    /// Start placing a structure, such as t1-land-factory
    #[arg(long, value_name = "TYPE", value_parser = structure_by_slug)]
    ghost: Option<sim::StructureTypeId>,
    /// Show a type's stats, such as light-tank or t1-land-factory
    #[arg(long, value_name = "TYPE", value_parser = parse_tooltip)]
    tooltip: Option<ui::TipType>,
    /// The debug HUD's detail (default off in play, otherwise summary)
    #[arg(long, value_enum)]
    hud: Option<hud::HudMode>,
    /// Whose intel to see: all (the default) or a player, 1 to 8
    #[arg(long, value_name = "WHO", value_parser = parse_viewpoint)]
    viewpoint: Option<Viewer>,
    /// Overlays: a list of blocked, sectors, flow and coverage, or all for
    /// the first three
    #[arg(long, value_name = "LIST", value_parser = parse_overlays)]
    overlay: Option<OverlayList>,
    /// Show the key help
    #[arg(long)]
    show_keys: bool,
    /// Keep showing a marker of each kind of order and an alert
    #[arg(long)]
    show_markers: bool,
    /// Turn lighting effects off, for comparison
    ///
    /// A list of shadows, terrain-shadow, openness, sky, occlusion,
    /// contact, bloom, grading, haze, valley-fog, clouds and
    /// soft-particles.
    #[arg(long, value_name = "LIST", value_parser = lighting::Without::parse)]
    without: Vec<lighting::Without>,
}

/// Units or structures selected at the start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Select {
    /// Every unit within this many metres of the starting view.
    Within(f32),
    /// Player 1's engineers.
    Engineers,
    /// Player 1's land factories, or nests.
    Factories,
    /// Player 1's radar structures.
    Radar,
}

#[derive(Clone, Copy, Debug)]
enum Viewer {
    All,
    /// A player, counted from 0.
    Player(u8),
}

#[derive(Clone, Copy, Debug, Default)]
struct OverlayList {
    overlays: Overlays,
    coverage: bool,
}

fn parse_difficulty(s: &str) -> Result<Difficulty, String> {
    Difficulty::parse(s).ok_or_else(|| "use easy, normal or hard".into())
}

fn parse_faction(s: &str) -> Result<Faction, String> {
    Faction::parse(s).ok_or_else(|| "use bastion, brood or lattice".into())
}

/// A percentage, as a fraction.
fn parse_volume(s: &str) -> Result<f32, String> {
    let pct = s.parse().ok().filter(|p| (0.0..=100.0).contains(p));
    pct.map(|p: f32| p / 100.0)
        .ok_or_else(|| "use 0 to 100".into())
}

fn parse_metres(s: &str) -> Result<f32, String> {
    let metres = s.parse().ok().filter(|m: &f32| m.is_finite() && *m > 0.0);
    metres.ok_or_else(|| "use a number of metres above 0".into())
}

fn parse_select(s: &str) -> Result<Select, String> {
    match s {
        "engineers" => Ok(Select::Engineers),
        "factories" => Ok(Select::Factories),
        "radar" => Ok(Select::Radar),
        _ => parse_metres(s)
            .map(Select::Within)
            .map_err(|_| "use engineers, factories, radar or a number of metres".into()),
    }
}

/// A structure type by its name in lower case with dashes, such as
/// `t1-land-factory`.
fn structure_by_slug(slug: &str) -> Result<sim::StructureTypeId, String> {
    sim::StructureTypeId::buildable()
        .find(|t| t.def().name.replace(' ', "-").eq_ignore_ascii_case(slug))
        .ok_or_else(|| "no such structure".into())
}

fn parse_tooltip(slug: &str) -> Result<ui::TipType, String> {
    ui::TipType::parse(slug).ok_or_else(|| "no such unit or structure".into())
}

fn parse_viewpoint(s: &str) -> Result<Viewer, String> {
    match s.parse() {
        _ if s == "all" => Ok(Viewer::All),
        Ok(p @ 1..=8) => Ok(Viewer::Player(p - 1)),
        _ => Err("use all or 1 to 8".into()),
    }
}

/// The coverage map with the debug overlays, which have a parser.
fn parse_overlays(list: &str) -> Result<OverlayList, String> {
    let (coverage, rest): (Vec<_>, Vec<_>) =
        list.split(',').partition(|name| name.trim() == "coverage");
    Ok(OverlayList {
        overlays: Overlays::parse(&rest.join(","))?,
        coverage: !coverage.is_empty(),
    })
}

/// An error for options that do not go together.
fn conflict(message: impl std::fmt::Display) -> clap::Error {
    Cli::command().error(ErrorKind::ArgumentConflict, message)
}

impl SetupArgs {
    fn given(&self) -> bool {
        self.ai.is_some()
            || !self.difficulty.is_empty()
            || !self.factions.is_empty()
            || self.map_km.is_some()
            || self.seed.is_some()
    }

    fn skirmish(self, spectate: bool) -> Result<Skirmish, clap::Error> {
        let (range, default) = if spectate { (2..=8, 2) } else { (1..=7, 1) };
        let ai = self.ai.unwrap_or(default);
        if !range.contains(&ai) {
            let (lo, hi) = range.into_inner();
            return Err(conflict(format!("--ai must be {lo} to {hi} here")));
        }
        let players = ai + usize::from(!spectate);
        if self.factions.len() > players {
            return Err(conflict("--factions names more factions than players"));
        }
        if self.difficulty.len() > ai {
            return Err(conflict("--difficulty names more levels than AI players"));
        }
        Ok(Skirmish {
            ai,
            difficulty: self.difficulty,
            factions: self.factions,
            map_km: self.map_km.unwrap_or(if players > 2 { 20 } else { 10 }),
            spectate,
            seed: self.seed.unwrap_or(SEED),
        })
    }
}

impl RecordArgs {
    fn target(self) -> Option<RecordTo> {
        match self.record {
            Some(path) => Some(RecordTo::File(path)),
            None => (!self.no_record).then(RecordTo::default_folder),
        }
    }
}

impl SceneArgs {
    /// The options that show the scene from its default start.
    fn options(self) -> Result<Options, clap::Error> {
        let mut o = Options::default();
        let scene = self.scene.unwrap_or_default();
        let skirmish = matches!(scene, Scene::Skirmish | Scene::Watch);
        if self.setup.given() && !skirmish {
            return Err(conflict(
                "the match options need --scene skirmish or --scene watch",
            ));
        }
        if self.faction.is_some()
            && !matches!(scene, Scene::GalleryUnits | Scene::GalleryStructures)
        {
            return Err(conflict(
                "--faction needs --scene gallery-units or --scene gallery-structures",
            ));
        }
        if self.replay.is_some() || self.load.is_some() {
            o.replay = self.replay;
            o.load = self.load;
            return Ok(o);
        }
        if skirmish {
            o.skirmish = Some(self.setup.skirmish(scene == Scene::Watch)?);
        }
        o.play = scene == Scene::PlayDemo;
        o.battle = scene == Scene::Battle;
        o.gallery = scene.gallery(self.faction);
        o.start_tick = match scene {
            Scene::Demo => DEMO_START_TICK,
            Scene::Battle => BATTLE_START_TICK,
            _ => 0,
        };
        if o.battle || o.gallery.is_some() {
            o.zoom = StartZoom::Close;
        }
        if let Some(set) = o.gallery {
            o.distance = gallery::camera_distance(set);
        }
        if scene.played() {
            o.viewpoint = Some(0);
        }
        Ok(o)
    }
}

impl ViewArgs {
    fn apply(self, o: &mut Options) -> Result<(), clap::Error> {
        if let Some(tick) = self.start_tick {
            o.start_tick = tick;
        }
        let close = self.focus.is_some() || self.distance.is_some();
        if close && self.zoom == Some(StartZoom::Strategic) {
            return Err(conflict(
                "--focus and --distance are for a close start, not --zoom strategic",
            ));
        }
        if close {
            o.zoom = StartZoom::Close;
        } else if let Some(zoom) = self.zoom {
            o.zoom = zoom;
        }
        if let Some(focus) = self.focus {
            o.focus = focus;
        }
        if let Some(distance) = self.distance {
            o.distance = distance;
        }
        if let Some(viewer) = self.viewpoint {
            if o.viewpoint.is_some() {
                return Err(conflict(
                    "--viewpoint is for spectating; a player sees their own intel",
                ));
            }
            o.viewpoint = match viewer {
                Viewer::All => None,
                Viewer::Player(p) => Some(p),
            };
        }
        let overlay = self.overlay.unwrap_or_default();
        o.overlays = overlay.overlays;
        o.coverage = overlay.coverage;
        o.select = self.select;
        o.ghost = self.ghost;
        o.tooltip = self.tooltip;
        o.hud = self.hud;
        o.show_keys = self.show_keys;
        o.show_markers = self.show_markers;
        o.without = self
            .without
            .into_iter()
            .fold(o.without, lighting::Without::and);
        Ok(())
    }
}

impl SoundArgs {
    fn apply(&self, o: &mut Options) {
        o.mute = self.mute;
        o.volume = self.volume;
    }
}

/// Where sound goes with or without `--no-audio`.
fn sink(no_audio: bool) -> audio::Sink {
    if no_audio {
        audio::Sink::Off
    } else {
        audio::Sink::Device
    }
}

impl MatchArgs {
    fn options(self, scene: Scene) -> Result<Options, clap::Error> {
        let args = SceneArgs {
            scene: Some(scene),
            setup: self.setup,
            ..Default::default()
        };
        let mut o = args.options()?;
        o.record = self.record.target();
        self.sound.apply(&mut o);
        Ok(o)
    }
}

impl Dev {
    fn options(self) -> Result<Options, clap::Error> {
        Ok(match self {
            Self::View {
                scene,
                view,
                record,
                sound,
                no_audio,
            } => {
                let mut o = scene.options()?;
                view.apply(&mut o)?;
                if o.recordable() {
                    o.record = record.target();
                } else if record.record.is_some() {
                    return Err(unrecordable());
                }
                sound.apply(&mut o);
                o.sound = sink(no_audio);
                o
            }
            Self::Shot { path, scene, view } => {
                let mut o = scene.options()?;
                view.apply(&mut o)?;
                o.screenshot = Some(path);
                o
            }
            Self::Bench {
                n,
                live,
                flip_zoom,
                scene,
                view,
                no_audio,
            } => {
                let mut o = scene.options()?;
                view.apply(&mut o)?;
                o.frame_bench_live = live;
                o.frame_bench = Some(if flip_zoom {
                    o.zoom_bench = Some(n);
                    n.saturating_mul(frame_bench::SWITCH_EVERY as u32)
                } else {
                    n
                });
                o.sound = sink(no_audio);
                o
            }
            Self::Run {
                tick,
                scene,
                record,
                save,
            } => {
                let mut o = scene.options()?;
                if record.is_some() && !o.recordable() {
                    return Err(unrecordable());
                }
                o.headless = Some(tick);
                o.record = record.map(RecordTo::File);
                o.save = save;
                o
            }
            Self::ExportSamples { dir } => Options {
                export_samples: Some(dir),
                ..Default::default()
            },
        })
    }
}

fn unrecordable() -> clap::Error {
    conflict("a replay, the battle and the galleries cannot be recorded")
}

impl Cli {
    fn options(self) -> Result<Options, clap::Error> {
        match self.command {
            None => self.play.options(Scene::Skirmish),
            Some(Command::Play(args)) => args.options(Scene::Skirmish),
            Some(Command::Watch(args)) => args.options(Scene::Watch),
            Some(Command::Replay {
                path,
                start_tick,
                sound,
            }) => {
                let mut o = Options {
                    replay: Some(path),
                    start_tick,
                    ..Default::default()
                };
                sound.apply(&mut o);
                Ok(o)
            }
            Some(Command::Load {
                path,
                record,
                sound,
            }) => {
                let mut o = Options {
                    load: Some(path),
                    record: record.target(),
                    ..Default::default()
                };
                sound.apply(&mut o);
                Ok(o)
            }
            Some(Command::Dev(dev)) => dev.options(),
        }
    }
}

/// Which view to start in.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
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
    /// What starts selected.
    pub select: Option<Select>,
    /// Overlays on at start.
    pub overlays: Overlays,
    /// Player 1 is controlled from the viewer instead of the script.
    pub play: bool,
    /// Where a close start looks.
    pub focus: Focus,
    /// Camera distance for a close start, in metres.
    pub distance: f32,
    /// Start placing a structure of this type, with its ghost at the
    /// centre of the view.
    pub ghost: Option<sim::StructureTypeId>,
    /// The debug HUD's starting detail; `None` for the default: the
    /// summary when spectating, hidden in play.
    pub hud: Option<hud::HudMode>,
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
    /// After a headless run, save the game here at the end.
    pub save: Option<PathBuf>,
    /// Show the battle scene: 16,000 units fighting.
    pub battle: bool,
    /// Show a model gallery instead of a match.
    pub gallery: Option<GallerySet>,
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
    pub fn difficulty(&self, k: usize) -> Difficulty {
        self.difficulty
            .get(k)
            .or(self.difficulty.last())
            .copied()
            .unwrap_or(Difficulty::Normal)
    }
}

/// What a close start looks at.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The heaviest fighting.
    Hotspot,
    /// The middle of the longest train, or a hub if no unit is riding.
    Rail,
    /// Player 1's base.
    Base,
}

impl Default for Options {
    /// Watches a match from its first tick, over the whole map.
    fn default() -> Self {
        Self {
            start_tick: 0,
            screenshot: None,
            zoom: StartZoom::Strategic,
            headless: None,
            select: None,
            overlays: Overlays::default(),
            play: false,
            focus: Focus::Hotspot,
            distance: 450.0,
            ghost: None,
            hud: None,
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
        }
    }
}

impl Options {
    /// Whether the view renders into an image instead of a window.
    pub fn offscreen(&self) -> bool {
        self.screenshot.is_some() || self.frame_bench.is_some()
    }

    /// Whether the scene is a match that a replay file can hold.
    fn recordable(&self) -> bool {
        self.replay.is_none() && !self.battle && self.gallery.is_none()
    }

    /// Options from the command line. Prints help or an error and exits
    /// if that is what the arguments ask for.
    pub fn from_args() -> Self {
        Self::parse(std::env::args_os()).unwrap_or_else(|e| e.exit())
    }

    /// Options from arguments, without the program name.
    #[cfg(test)]
    pub fn from_args_iter<S: Into<OsString>>(
        args: impl IntoIterator<Item = S>,
    ) -> Result<Self, clap::Error> {
        let name = OsString::from("client");
        Self::parse(std::iter::once(name).chain(args.into_iter().map(Into::into)))
    }

    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, clap::Error> {
        Cli::try_parse_from(args)?.options()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Options from a command line split at spaces.
    fn parse(line: &str) -> Result<Options, clap::Error> {
        Options::from_args_iter(line.split_whitespace())
    }

    fn valid(line: &str) -> Options {
        parse(line).unwrap_or_else(|e| panic!("{line}: {e}"))
    }

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn bare_client_plays_a_skirmish() {
        for line in ["", "play"] {
            let o = valid(line);
            let s = o.skirmish.expect("a skirmish");
            assert_eq!((s.ai, s.spectate, s.map_km, s.seed), (1, false, 10, SEED));
            assert_eq!((o.viewpoint, o.start_tick), (Some(0), 0));
            assert_eq!(o.record, Some(RecordTo::default_folder()));
        }
        let s = valid("--seed 7 --difficulty hard").skirmish.expect("one");
        assert_eq!((s.seed, s.difficulty(0)), (7, Difficulty::Hard));
        assert_eq!(valid("--ai 3").skirmish.expect("one").map_km, 20);
        assert!(parse("--ai 3 watch").is_err());
    }

    #[test]
    fn watching_needs_two_ai_players() {
        let o = valid("watch");
        let s = o.skirmish.expect("a skirmish");
        assert_eq!((s.ai, s.players(), o.viewpoint), (2, 2, None));
        assert_eq!(valid("watch --ai 8").skirmish.expect("one").players(), 8);
        for line in ["watch --ai 1", "watch --ai 9", "play --ai 8", "--ai 0"] {
            assert!(parse(line).is_err(), "{line}");
        }
    }

    #[test]
    fn match_options_are_checked() {
        for line in [
            "--map-km 15",
            "--difficulty brutal",
            "--difficulty hard,easy",
            "--factions vanguard",
            "--factions brood,brood,brood",
            "--record x.replay --no-record",
            "--volume 120",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
        assert_eq!(valid("--no-record").record, None);
    }

    #[test]
    fn replay_and_load_name_a_file() {
        let o = valid("replay a.replay --start-tick 900");
        assert_eq!((o.replay, o.start_tick), (Some("a.replay".into()), 900));
        assert_eq!(o.record, None);
        let o = valid("load a.save");
        assert_eq!(o.load, Some("a.save".into()));
        assert_eq!(o.record, Some(RecordTo::default_folder()));
        assert!(parse("replay").is_err());
        assert!(parse("replay a.replay --ai 2").is_err());
    }

    #[test]
    fn scenes_have_their_own_starts() {
        let o = valid("dev shot x.png");
        assert_eq!(
            (o.start_tick, o.zoom),
            (DEMO_START_TICK, StartZoom::Strategic)
        );
        let o = valid("dev shot x.png --scene battle");
        assert_eq!(
            (o.start_tick, o.zoom),
            (BATTLE_START_TICK, StartZoom::Close)
        );
        let o = valid("dev shot x.png --scene play-demo --start-tick 3000");
        assert_eq!((o.play, o.viewpoint, o.start_tick), (true, Some(0), 3_000));
        let o = valid("dev shot x.png --scene gallery-instanced");
        assert_eq!(o.gallery, Some(GallerySet::Instanced));
        assert_eq!(o.distance, gallery::camera_distance(GallerySet::Instanced));
        let o = valid("dev shot x.png --scene gallery-units --faction brood");
        let brood = GallerySet::Units(Some(Faction::Brood));
        assert_eq!(o.gallery, Some(brood));
        assert_eq!(o.distance, gallery::camera_distance(brood));
        let o = valid("dev run 600 --scene watch --ai 4 --save x.save");
        assert_eq!((o.headless, o.record), (Some(600), None));
        assert_eq!(o.skirmish.expect("one").ai, 4);
    }

    #[test]
    fn scene_conflicts_are_errors() {
        for line in [
            "dev shot x.png --seed 7",
            "dev shot x.png --faction brood",
            "dev shot x.png --scene gallery-factions --faction brood",
            "dev shot x.png --scene battle --ai 2",
            "dev shot x.png --scene demo --load x.save",
            "dev shot x.png --replay x.replay --load x.save",
            "dev shot x.png --scene skirmish --viewpoint 2",
            "dev shot x.png --zoom strategic --focus base",
            "dev run 10 --scene battle --record x.replay",
            "dev view --replay x.replay --record y.replay",
            "dev view --save x.save",
            "dev bench 0",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }

    #[test]
    fn the_view_does_not_depend_on_order() {
        for line in [
            "dev view --zoom close --focus base",
            "dev view --focus base --zoom close",
            "dev view --focus base",
        ] {
            let o = valid(line);
            assert_eq!((o.zoom, o.focus), (StartZoom::Close, Focus::Base));
        }
        assert_eq!(valid("dev view --distance 90").zoom, StartZoom::Close);
    }

    #[test]
    fn view_options_parse() {
        let o = valid(
            "dev view --select radar --overlay flow,coverage --hud off --viewpoint 2 \
             --ghost t1-land-factory --tooltip light-tank --without sky --without haze,bloom",
        );
        assert_eq!(o.select, Some(Select::Radar));
        assert_eq!(o.overlays.as_array(), [false, false, true]);
        assert!(o.coverage && o.ghost.is_some() && o.tooltip.is_some());
        assert_eq!((o.hud, o.viewpoint), (Some(hud::HudMode::Off), Some(1)));
        assert!(!o.without.has(lighting::Effect::Sky));
        assert!(!o.without.has(lighting::Effect::Bloom));
        assert!(o.without.has(lighting::Effect::Shadows));
        assert_eq!(
            valid("dev view --select 300").select,
            Some(Select::Within(300.0))
        );
        assert!(!valid("dev view --overlay all").coverage);
        for line in ["--select nan", "--select tanks", "--overlay fog"] {
            assert!(parse(&format!("dev view {line}")).is_err(), "{line}");
        }
    }

    #[test]
    fn benches_count_frames_or_switches() {
        let o = valid("dev bench 100 --scene battle --live");
        assert_eq!((o.frame_bench, o.zoom_bench), (Some(100), None));
        assert!(o.frame_bench_live && o.offscreen());
        let o = valid("dev bench 4 --flip-zoom");
        let frames = 4 * frame_bench::SWITCH_EVERY as u32;
        assert_eq!((o.frame_bench, o.zoom_bench), (Some(frames), Some(4)));
    }
}
