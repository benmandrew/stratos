//! The gameplay interface: the economy bar along the top, the selection
//! panel, the engineers' build menu with its placement ghost, and the
//! factory panel. Buttons are plain UI nodes, hit-tested against the
//! cursor here rather than through Bevy's picking.
//!
//! - The economy bar shows mass and energy: a bar for what is stored
//!   against capacity, the amount stored, income and spending. Then the
//!   unit count, the structure count once it nears its cap, and a stall
//!   warning with the efficiency. With `--play` it shows blue only, in
//!   one row that ends with the idle engineers, the match clock, the
//!   frame rate and a key hint. Spectating, it shows every player, and a
//!   row of its own names the viewpoint and ends with the clock, frame
//!   rate and hint.
//! - With engineers selected, the build menu lists what they can build.
//!   Clicking a type starts placing it: a ghost follows the cursor, green
//!   where the site is valid and red where not, and a left-click orders
//!   the build. Shift-click queues it and keeps placing. Right-click or
//!   Escape stops.
//! - With factories selected, the factory panel shows their group: what
//!   each factory builds and how far along, the shared queue, and buttons
//!   by tier with the count queued. A left-click queues one (Shift:
//!   five), a right-click removes one. Repeat, Group, Upgrade and Clear
//!   act on the selected factories. Other structures that upgrade, such
//!   as extractors, get an Upgrade button.
//! - Hovering a build or factory button shows the type's stats: health,
//!   speed, weapons with range and damage per second, cost and build
//!   time; hovering an Upgrade button shows its cost and time. The
//!   selection panel shows the stats for a selection of one type, and is
//!   hidden while nothing is selected.
//! - Units of Brood that can fuse get a Fuse button, and its nests an
//!   auto-fuse setting; see `faction_panel.rs`.
//! - In play as Bastion, a button after the counts shows the power grid's
//!   focus and bonus, and steps the focus; see `faction_panel.rs`.
//! - While an order key waits for a click, or a structure is being
//!   placed, a hint under the top bar says what to click.

use std::fmt::Write;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use sim::{CommandKind, Faction, StructureKind, StructureTypeId, UNIT_TYPES, UnitTypeId};

use crate::camera::{RtsCamera, ground_at};
use crate::faction_panel::Place;
use crate::select::{Mode, Selection, send};
use crate::view::{PLAYER_COLOURS, player_name};
use crate::{Game, Options, faction_panel};

/// Text colours.
const DIM: Color = Color::srgb(0.6, 0.6, 0.6);
pub const BRIGHT: Color = Color::srgb(0.92, 0.92, 0.92);
const MASS: Color = Color::srgb(0.4, 0.9, 0.45);
const ENERGY: Color = Color::srgb(1.0, 0.85, 0.25);
const WARN: Color = Color::srgb(1.0, 0.3, 0.25);
const PANEL: Color = Color::srgba(0.02, 0.03, 0.05, 0.78);
pub const BUTTON: Color = Color::srgb(0.16, 0.19, 0.24);
const BUTTON_LOCKED: Color = Color::srgb(0.1, 0.11, 0.13);
const BUTTON_ON: Color = Color::srgb(0.2, 0.42, 0.3);
/// Width of the resource bars, in pixels.
const BAR_PX: f32 = 150.0;
/// Width of the stored, income and spending text: 20 characters of the
/// 13 px monospaced font, which [`resource_text`] never exceeds.
const RESOURCE_TEXT_PX: f32 = 160.0;
/// The structure count shows once it reaches this share of the cap.
const STRUCTURE_SHOWN: f32 = 0.9;
/// Height of the economy bar for one player, in pixels.
pub const BAR_ROW_PX: f32 = 26.0;

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Placing>()
            .init_resource::<UiPointer>()
            .init_resource::<PanelKey>()
            .init_resource::<UpgradeTip>()
            .init_resource::<faction_panel::GridTip>()
            .add_systems(
                Startup,
                (spawn_top_bar, spawn_panels, spawn_ghost, spawn_tooltip),
            )
            .add_systems(
                Update,
                (show_tooltip, update_fps, update_spectate_label, update_hint),
            )
            .add_systems(PostStartup, preplace)
            .add_systems(
                Update,
                (track_pointer, click_buttons, place_structure)
                    .chain()
                    .in_set(UiInput)
                    .in_set(crate::link::UsesGame),
            )
            .add_systems(
                Update,
                (
                    update_top_bar,
                    update_clock,
                    update_selection_panel,
                    (rebuild_command_panel, update_command_panel).chain(),
                    draw_ghost,
                    faction_panel::draw_rail,
                )
                    .in_set(crate::link::UsesGame),
            );
    }
}

/// Systems that read the pointer for the interface; world clicks run
/// after them.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct UiInput;

/// Which player the viewer controls: blue with `--play` or a skirmish,
/// none when spectating, where orders go out as their owners.
#[derive(Resource, Clone, Copy, Debug)]
pub struct Control {
    pub player: Option<u8>,
    /// Players in the match.
    pub players: usize,
}

impl Control {
    /// Rows of the economy bar: one per player shown, then the clock row
    /// when spectating.
    pub fn bar_rows(&self) -> usize {
        shown_players(self).len() + usize::from(self.player.is_none())
    }
}

/// The pointer and the interface this frame.
#[derive(Resource, Default)]
pub struct UiPointer {
    /// Over a panel.
    pub over: bool,
    /// A press this frame was used by the interface.
    pub consumed: bool,
}

/// The structure being placed, if any, and where its ghost is.
#[derive(Resource, Default)]
pub struct Placing {
    pub stype: Option<StructureTypeId>,
    pub pos: Option<sim::Vec2>,
}

/// What a button does.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Build(StructureTypeId),
    Queue(UnitTypeId),
    Repeat,
    Group,
    Upgrade,
    Clear,
    Grid,
    Fuse,
    AutoFuse,
}

/// Marks a panel that takes the pointer.
#[derive(Component)]
struct Panel;

#[derive(Component)]
struct CommandPanel;

#[derive(Component)]
struct SelectionText;

/// Economy bar parts, by player.
#[derive(Component)]
enum Eco {
    MassFill(usize),
    EnergyFill(usize),
    MassText(usize),
    EnergyText(usize),
    Info(usize),
    Stall(usize),
    /// The power grid button and its label, in play.
    Grid(usize),
}

/// The match clock, speed and paused marker, at the end of the player's
/// row in play, or of the clock row when spectating.
#[derive(Component)]
struct Clock;

/// The idle engineer count, before the clock in play.
#[derive(Component)]
struct IdleCount;

/// The frame rate, after the clock.
#[derive(Component)]
struct Fps;

/// What the spectator sees through, at the start of the clock row.
#[derive(Component)]
struct SpectateLabel;

/// The hint under the top bar while an order key waits for a click.
#[derive(Component)]
struct HintRoot;

#[derive(Component)]
struct HintText;

/// The selection panel, hidden while nothing is selected.
#[derive(Component)]
struct SelectionPanel;

/// The structure type the Upgrade button on show leads to, for its
/// tooltip.
#[derive(Resource, Default)]
struct UpgradeTip(Option<StructureTypeId>);

/// The stats box shown while the pointer is over a build or factory
/// button.
#[derive(Component)]
struct Tooltip;

#[derive(Component)]
struct TooltipText;

/// Factory panel parts updated every frame.
#[derive(Component)]
pub enum Live {
    Header,
    Queue,
    Count(UnitTypeId),
    RepeatLabel,
    UpgradeLabel,
    AutoFuseLabel,
}

/// The translucent box that shows where a structure would go.
#[derive(Component)]
struct Ghost;

#[derive(Resource)]
struct GhostMaterials {
    valid: Handle<StandardMaterial>,
    invalid: Handle<StandardMaterial>,
}

pub fn font(size: f32) -> TextFont {
    TextFont {
        font_size: FontSize::Px(size),
        ..default()
    }
}

/// The players the economy bar shows.
pub fn shown_players(control: &Control) -> Vec<usize> {
    match control.player {
        Some(p) => vec![usize::from(p)],
        None => (0..control.players).collect(),
    }
}

fn spawn_top_bar(mut commands: Commands, control: Res<Control>) {
    let bar = |commands: &mut ChildSpawnerCommands, fill: Eco, colour: Color| {
        commands
            .spawn((
                Node {
                    width: px(BAR_PX),
                    height: px(9),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.12, 0.13, 0.15)),
            ))
            .with_children(|b| {
                b.spawn((
                    Node {
                        width: percent(0),
                        height: percent(100),
                        ..default()
                    },
                    BackgroundColor(colour),
                    fill,
                ));
            });
    };
    // The right end of a row: the idle engineers in play, the clock, the
    // frame rate and the key hint.
    let tail = |row: &mut ChildSpawnerCommands, idle: bool| {
        row.spawn(Node {
            flex_grow: 1.0,
            ..default()
        });
        if idle {
            row.spawn((
                Text::default(),
                font(13.0),
                TextColor(ENERGY),
                TextLayout::no_wrap(),
                IdleCount,
            ));
        }
        row.spawn((
            Text::default(),
            font(14.0),
            TextColor(BRIGHT),
            TextLayout::no_wrap(),
            Clock,
        ));
        row.spawn((
            Text::default(),
            font(13.0),
            TextColor(DIM),
            TextLayout::no_wrap(),
            Fps,
            Node {
                min_width: px(56),
                ..default()
            },
        ));
        row.spawn((
            Text::new("? keys"),
            font(13.0),
            TextColor(DIM),
            TextLayout::no_wrap(),
        ));
    };
    commands
        .spawn((
            Panel,
            Node {
                position_type: PositionType::Absolute,
                top: px(0),
                left: px(0),
                right: px(0),
                padding: UiRect::axes(px(12), px(3)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(PANEL),
        ))
        .with_children(|top| {
            for p in shown_players(&control) {
                top.spawn(Node {
                    height: px(BAR_ROW_PX - 6.0),
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new(capitalised(player_name(p as u8))),
                        font(14.0),
                        TextColor(PLAYER_COLOURS[p.min(PLAYER_COLOURS.len() - 1)]),
                        Node {
                            width: px(58),
                            ..default()
                        },
                    ));
                    row.spawn((Text::new("Mass"), font(13.0), TextColor(MASS)));
                    bar(row, Eco::MassFill(p), MASS);
                    row.spawn((
                        Text::default(),
                        font(13.0),
                        TextColor(BRIGHT),
                        Eco::MassText(p),
                        TextLayout::no_wrap(),
                        Node {
                            width: px(RESOURCE_TEXT_PX),
                            ..default()
                        },
                    ));
                    row.spawn((Text::new("Energy"), font(13.0), TextColor(ENERGY)));
                    bar(row, Eco::EnergyFill(p), ENERGY);
                    row.spawn((
                        Text::default(),
                        font(13.0),
                        TextColor(BRIGHT),
                        Eco::EnergyText(p),
                        TextLayout::no_wrap(),
                        Node {
                            width: px(RESOURCE_TEXT_PX),
                            ..default()
                        },
                    ));
                    row.spawn((
                        Text::default(),
                        font(13.0),
                        TextColor(DIM),
                        TextLayout::no_wrap(),
                        Eco::Info(p),
                    ));
                    if control.player.is_some() {
                        row.spawn((
                            Action::Grid,
                            Eco::Grid(p),
                            Node {
                                padding: UiRect::axes(px(6), px(1)),
                                display: Display::None,
                                ..default()
                            },
                            BackgroundColor(BUTTON),
                            children![(
                                Text::default(),
                                font(13.0),
                                TextColor(BRIGHT),
                                TextLayout::no_wrap(),
                                Eco::Grid(p),
                            )],
                        ));
                    }
                    row.spawn((
                        Text::default(),
                        font(14.0),
                        TextColor(WARN),
                        TextLayout::no_wrap(),
                        Eco::Stall(p),
                    ));
                    if control.player.is_some() {
                        tail(row, true);
                    }
                });
            }
            if control.player.is_none() {
                top.spawn(Node {
                    height: px(BAR_ROW_PX - 6.0),
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::default(),
                        font(13.0),
                        TextColor(DIM),
                        TextLayout::no_wrap(),
                        SpectateLabel,
                    ));
                    tail(row, false);
                });
            }
        });
    commands
        .spawn((
            HintRoot,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                top: px(control.bar_rows() as f32 * BAR_ROW_PX + 10.0),
                left: px(0),
                right: px(0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|h| {
            h.spawn((
                Node {
                    padding: UiRect::axes(px(10), px(5)),
                    ..default()
                },
                BackgroundColor(PANEL),
                children![(Text::default(), font(14.0), TextColor(BRIGHT), HintText)],
            ));
        });
}

/// The clock and paused marker, and the idle engineer count while any
/// engineer is idle.
fn update_clock(
    game: Res<Game>,
    virt: Res<Time<Virtual>>,
    idle: Res<crate::controls::IdleEngineers>,
    mut clock: Query<&mut Text, (With<Clock>, Without<IdleCount>)>,
    mut count: Query<&mut Text, With<IdleCount>>,
) {
    for mut t in &mut clock {
        set(
            &mut t,
            clock_text(
                game.sim.current_tick(),
                virt.relative_speed(),
                virt.is_paused(),
            ),
        );
    }
    for mut t in &mut count {
        set(&mut t, idle_text(idle.ids.len()));
    }
}

/// The idle engineer count, empty while none is idle.
fn idle_text(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "1 idle engineer".to_owned(),
        n => format!("{n} idle engineers"),
    }
}

/// The frame rate, twice a second, in red below 30.
fn update_fps(
    diagnostics: Res<DiagnosticsStore>,
    time: Res<Time<Real>>,
    mut last: Local<f32>,
    mut text: Query<(&mut Text, &mut TextColor), With<Fps>>,
) {
    let now = time.elapsed_secs();
    if now - *last < 0.5 {
        return;
    }
    *last = now;
    let Some(fps) = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
    else {
        return;
    };
    for (mut t, mut colour) in &mut text {
        set(&mut t, format!("{fps:.0} fps"));
        let c = if fps < 30.0 { WARN } else { DIM };
        if colour.0 != c {
            colour.0 = c;
        }
    }
}

/// Names the spectator's viewpoint at the start of the clock row.
fn update_spectate_label(
    viewpoint: Res<crate::intel::Viewpoint>,
    mut text: Query<&mut Text, With<SpectateLabel>>,
) {
    for mut t in &mut text {
        let label = match viewpoint.0 {
            None => "Spectating, all-seeing".to_owned(),
            Some(p) => format!("Spectating as {}", capitalised(player_name(p))),
        };
        set(&mut t, label);
    }
}

/// What to click while an order key waits, or a structure is placed.
fn hint_text(mode: Option<Mode>, ferry_pickup: bool, placing: Option<StructureTypeId>) -> String {
    if let Some(t) = placing {
        return format!(
            "Place {}: left-click; Shift keeps placing; right-click stops",
            t.def().name
        );
    }
    let what = match mode {
        None => return String::new(),
        Some(Mode::AttackMove) => "Attack-move: right-click a point",
        Some(Mode::Patrol) => "Patrol: right-click the far end",
        Some(Mode::Guard) => "Guard: right-click a unit or structure of yours",
        Some(Mode::AreaReclaim) => "Area reclaim: right-click the centre",
        Some(Mode::PatrolReclaim) => "Reclaim patrol: right-click the far end",
        Some(Mode::Unload) => "Unload: right-click where to set down",
        Some(Mode::Ferry) if !ferry_pickup => "Ferry: right-click the pick-up point",
        Some(Mode::Ferry) => "Ferry: right-click the drop-off point",
    };
    format!("{what}; Escape cancels")
}

fn update_hint(
    selection: Res<Selection>,
    placing: Res<Placing>,
    mut root: Single<&mut Visibility, With<HintRoot>>,
    mut text: Single<&mut Text, With<HintText>>,
) {
    let hint = hint_text(
        selection.mode,
        selection.ferry_pickup.is_some(),
        placing.stype,
    );
    let shown = if hint.is_empty() {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    if **root != shown {
        **root = shown;
    }
    set(&mut text, hint);
}

/// The match clock at `tick`, the speed when not 1x, and whether paused.
pub fn clock_text(tick: u32, speed: f32, paused: bool) -> String {
    let secs = tick / sim::TICK_RATE_HZ;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut text = if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    };
    if speed != 1.0 {
        let _ = write!(text, "  {speed}x");
    }
    if paused {
        text.push_str("  PAUSED");
    }
    text
}

fn spawn_panels(mut commands: Commands) {
    commands.spawn((
        Panel,
        SelectionPanel,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            bottom: px(10),
            left: px(10),
            width: px(330),
            padding: UiRect::all(px(8)),
            ..default()
        },
        BackgroundColor(PANEL),
        children![(
            Text::default(),
            font(13.0),
            TextColor(BRIGHT),
            SelectionText
        )],
    ));
    commands.spawn((
        Panel,
        CommandPanel,
        Node {
            position_type: PositionType::Absolute,
            bottom: px(10),
            left: px(350),
            max_width: px(1240),
            padding: UiRect::all(px(8)),
            flex_direction: FlexDirection::Column,
            row_gap: px(5),
            ..default()
        },
        BackgroundColor(PANEL),
        Visibility::Hidden,
    ));
}

fn spawn_ghost(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut warm: ResMut<crate::warm_up::WarmUp>,
) {
    let ghost = |c: Color| StandardMaterial {
        base_color: c.with_alpha(0.35),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    };
    let materials = GhostMaterials {
        valid: materials.add(ghost(Color::srgb(0.3, 1.0, 0.4))),
        invalid: materials.add(ghost(Color::srgb(1.0, 0.25, 0.2))),
    };
    let mesh = meshes.add(Mesh::from(Cuboid::new(1.0, 1.0, 1.0)).translated_by(Vec3::Y * 0.5));
    warm.add(&mesh, materials.valid.clone());
    commands.spawn((
        Ghost,
        Mesh3d(mesh),
        MeshMaterial3d(materials.valid.clone()),
        Transform::default(),
        Visibility::Hidden,
    ));
    commands.insert_resource(materials);
}

fn spawn_tooltip(mut commands: Commands) {
    commands.spawn((
        Tooltip,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            max_width: px(TOOLTIP_PX),
            padding: UiRect::all(px(8)),
            border: UiRect::all(px(1)),
            ..default()
        },
        BackgroundColor(Color::srgb(0.03, 0.04, 0.06)),
        BorderColor::all(Color::srgb(0.3, 0.34, 0.4)),
        GlobalZIndex(10),
        children![(Text::default(), font(13.0), TextColor(BRIGHT), TooltipText)],
    ));
}

/// Width of the stats box at most, in pixels.
const TOOLTIP_PX: f32 = 360.0;

/// While the pointer is over a build or factory button, shows that
/// type's stats above it. With `--tooltip`, shows a type's stats over the
/// command panel from the start.
fn show_tooltip(
    window: Query<&Window, With<PrimaryWindow>>,
    options: Res<Options>,
    upgrade: Res<UpgradeTip>,
    grid: Res<faction_panel::GridTip>,
    buttons: Query<(
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        &Action,
    )>,
    tip: Single<(&mut Node, &mut Visibility), With<Tooltip>>,
    mut text: Single<&mut Text, With<TooltipText>>,
) {
    let (mut node, mut visibility) = tip.into_inner();
    let hovered = window.single().ok().and_then(|w| {
        let cursor = w.physical_cursor_position()?;
        let logical = w.cursor_position()?;
        buttons
            .iter()
            .find(|(n, t, vis, _)| vis.get() && n.contains_point(**t, cursor))
            .map(|(_, _, _, a)| (*a, logical, w.size()))
    });
    let (stats, at, size) = match hovered {
        Some((Action::Build(t), at, size)) => (structure_stats(t), at, size),
        Some((Action::Queue(t), at, size)) => (unit_stats(t), at, size),
        Some((Action::Grid, at, size)) => (grid.0.clone(), at, size),
        Some((Action::Fuse, at, size)) => (faction_panel::fuse_tip(), at, size),
        Some((Action::AutoFuse, at, size)) => (faction_panel::auto_fuse_tip(), at, size),
        Some((Action::Upgrade, at, size)) if upgrade.0.is_some() => {
            (upgrade.0.map_or_else(String::new, upgrade_stats), at, size)
        }
        _ => match options.tooltip {
            Some(t) => (
                t.stats(),
                Vec2::new(360.0, crate::VIEW_SIZE.y as f32 - 170.0),
                crate::VIEW_SIZE.as_vec2(),
            ),
            None => {
                if *visibility != Visibility::Hidden {
                    *visibility = Visibility::Hidden;
                }
                return;
            }
        },
    };
    if text.0 != stats {
        text.0 = stats;
    }
    let left = px(at.x.clamp(0.0, (size.x - TOOLTIP_PX).max(0.0)));
    let bottom = px(size.y - at.y + 14.0);
    if node.left != left || node.bottom != bottom {
        node.left = left;
        node.bottom = bottom;
    }
    if *visibility != Visibility::Inherited {
        *visibility = Visibility::Inherited;
    }
}

/// A type whose stats `--tooltip` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipType {
    Unit(UnitTypeId),
    Structure(StructureTypeId),
}

impl TipType {
    /// A unit or structure type by its name in lower case with dashes,
    /// such as `light-tank` or `t1-land-factory`.
    pub fn parse(slug: &str) -> Option<Self> {
        let matches = |name: &str| name.replace(' ', "-").eq_ignore_ascii_case(slug);
        (0..UNIT_TYPES.len())
            .map(|k| UnitTypeId(k as u8))
            .find(|t| matches(t.def().name))
            .map(Self::Unit)
            .or_else(|| {
                StructureTypeId::buildable()
                    .find(|t| matches(t.def().name))
                    .map(Self::Structure)
            })
    }

    fn stats(self) -> String {
        match self {
            Self::Unit(t) => unit_stats(t),
            Self::Structure(t) => structure_stats(t),
        }
    }
}

/// An upgrade's target, cost and time.
fn upgrade_stats(to: StructureTypeId) -> String {
    let d = to.def();
    format!(
        "Upgrade to {} (T{})\ncost {:.0} mass, {:.0} energy\ntakes {:.0} s, and stops production meanwhile",
        d.name, d.tier, d.mass, d.energy, d.upgrade_secs
    )
}

/// A name with its first letter in capitals.
pub fn capitalised(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// One line per weapon: its range, damage per second, what it hits and
/// any blast.
fn weapon_lines(s: &mut String, weapons: &[sim::Weapon]) {
    for w in weapons {
        let _ = write!(s, "\n{}: {:.0} m, {:.0} dps", w.name, w.range, w.dps());
        if w.min_range > 0.0 {
            let _ = write!(s, ", from {:.0} m", w.min_range);
        }
        if w.targets == sim::Targets::AIR {
            s.push_str(", air only");
        } else if w.targets == sim::Targets::BOTH {
            s.push_str(", ground and air");
        }
        if w.damage_radius > 0.0 {
            let _ = write!(s, ", {:.0} m blast", w.damage_radius);
        }
    }
}

/// A unit type's name and stats: health, speed, sight, weapons, build
/// rate, cost and build time.
pub fn unit_stats(t: UnitTypeId) -> String {
    let d = t.def();
    format!(
        "{} (T{}){}",
        capitalised(d.name),
        d.tier,
        unit_stat_lines(t)
    )
}

/// [`unit_stats`] without the name, each line after a line break.
pub fn unit_stat_lines(t: UnitTypeId) -> String {
    let d = t.def();
    let mut s = String::new();
    let _ = write!(
        s,
        "\nhealth {:.0}   speed {:.0} m/s   vision {:.0} m",
        d.health, d.max_speed, d.vision
    );
    if let Some(sh) = d.shield {
        let _ = write!(
            s,
            "\npersonal shield {:.0} health, {:.0}/s regeneration",
            sh.health, sh.regen
        );
    }
    if d.radar > 0.0 {
        let _ = write!(s, "   radar {:.0} m", d.radar);
    }
    weapon_lines(&mut s, d.weapons);
    if d.is_engineer() {
        let _ = write!(s, "\nbuilds at {}x a T1 engineer", d.build_rate);
    }
    if d.is_transport() {
        let _ = write!(
            s,
            "\ncarries {} slots: small units take 1, medium 2, large 4",
            d.capacity
        );
    }
    if d.buildable {
        let _ = write!(s, "\ncost {:.0} mass, {:.0} energy", d.mass, d.energy);
        let _ = match t.assembly_site() {
            Some(site) => write!(s, "\nbuilt in the open by T{} engineers", site.def().tier),
            None => write!(
                s,
                "\nbuild time {:.0} s at a T{} factory",
                d.build_time, d.tier
            ),
        };
    }
    s.push_str(faction_panel::unit_note(t).unwrap_or_default());
    faction_panel::fuse_lines(&mut s, t);
    s
}

/// A structure type's name and stats: health, cost, build time, what it
/// produces or stores, weapons, shield, sight and upkeep.
pub fn structure_stats(t: StructureTypeId) -> String {
    let d = t.def();
    if let Some(unit) = d.assembles {
        // The unit it becomes, not the site, is what the player buys.
        let mut s = unit_stats(unit);
        let _ = write!(
            s,
            "\nbuild time {:.0} s for one T1 engineer\nsite health {:.0}",
            d.work, d.health
        );
        s.push_str(faction_panel::structure_note(t).unwrap_or_default());
        return s;
    }
    let mut s = format!("{} (T{})", capitalised(d.name), d.tier);
    let _ = write!(
        s,
        "\nhealth {:.0}\ncost {:.0} mass, {:.0} energy",
        d.health, d.mass, d.energy
    );
    if d.work > 0.0 {
        let _ = write!(s, "\nbuild time {:.0} s for one T1 engineer", d.work);
    }
    if d.mass_income > 0.0 || d.energy_income > 0.0 {
        let _ = write!(
            s,
            "\nproduces {} mass/s, {} energy/s",
            d.mass_income, d.energy_income
        );
    }
    faction_panel::nest_lines(&mut s, t);
    if d.mass_storage > 0.0 || d.energy_storage > 0.0 {
        let _ = write!(
            s,
            "\nstores {:.0} mass, {:.0} energy",
            d.mass_storage, d.energy_storage
        );
    }
    weapon_lines(&mut s, d.weapons);
    if let Some(sh) = d.shield {
        let _ = write!(
            s,
            "\nshield {:.0} m, {:.0} health, {:.0}/s regeneration",
            sh.radius, sh.health, sh.regen
        );
    }
    if d.radar > 0.0 {
        let _ = write!(s, "\nradar {:.0} m", d.radar);
    }
    if d.vision > 0.0 {
        let _ = write!(s, "\nvision {:.0} m", d.vision);
    }
    if d.energy_upkeep > 0.0 {
        let _ = write!(s, "\nupkeep {:.0} energy/s", d.energy_upkeep);
    }
    if let Some(next) = d.upgrade_to {
        let _ = write!(s, "\nupgrades to {}", next.def().name);
    }
    s.push_str(faction_panel::structure_note(t).unwrap_or_default());
    s
}

/// `--ghost`: starts placing a structure, with its ghost on the first
/// valid site for blue near the centre of the view.
fn preplace(
    mut placing: ResMut<Placing>,
    options: Res<Options>,
    rts: Res<RtsCamera>,
    game: Res<Game>,
) {
    let Some(stype) = options.ghost else {
        return;
    };
    placing.stype = Some(stype);
    let mut spots: Vec<sim::Vec2> = (-8..=8)
        .flat_map(|i| (-8..=8).map(move |j| sim::Vec2::new(i as f32, j as f32) * 20.0))
        .collect();
    spots.sort_by(|a, b| a.length().total_cmp(&b.length()));
    let near = rts.focus + sim::Vec2::new(0.0, -80.0);
    placing.pos = spots
        .into_iter()
        .map(|d| near + d)
        .find(|&p| game.sim.check_site(0, stype, p).is_some())
        .or(Some(near));
}

/// Notes whether the pointer is over a panel, and clears last frame's
/// press.
fn track_pointer(
    mut pointer: ResMut<UiPointer>,
    window: Query<&Window, With<PrimaryWindow>>,
    panels: Query<(&ComputedNode, &UiGlobalTransform, &InheritedVisibility), With<Panel>>,
) {
    pointer.consumed = false;
    pointer.over = false;
    let Some(cursor) = window
        .single()
        .ok()
        .and_then(Window::physical_cursor_position)
    else {
        return;
    };
    pointer.over = panels
        .iter()
        .any(|(node, t, vis)| vis.get() && node.contains_point(*t, cursor));
}

/// The owner of the selection, if the viewer may order it: blue with
/// `--play`, and in the spectator demo the owner of the first selected
/// unit or structure.
fn selection_owner(game: &Game, selection: &Selection, control: &Control) -> Option<u8> {
    if let Some(p) = control.player {
        return Some(p);
    }
    let units = game.sim.units();
    let s = game.sim.structures();
    selection
        .unit_rows(game)
        .first()
        .map(|&i| units.owners()[i])
        .or_else(|| {
            selection
                .structure_rows(game)
                .first()
                .map(|&j| s.owners()[j])
        })
}

/// Runs the action of the button under the cursor on a press.
#[allow(clippy::too_many_arguments)]
fn click_buttons(
    mut pointer: ResMut<UiPointer>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Query<&Window, With<PrimaryWindow>>,
    buttons: Query<(
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        &Action,
    )>,
    mut selection: ResMut<Selection>,
    mut placing: ResMut<Placing>,
    mut game: ResMut<Game>,
    control: Res<Control>,
) {
    let left = mouse.just_pressed(MouseButton::Left);
    let right = mouse.just_pressed(MouseButton::Right);
    if !left && !right {
        return;
    }
    let Some(cursor) = window
        .single()
        .ok()
        .and_then(Window::physical_cursor_position)
    else {
        return;
    };
    let Some(&action) = buttons
        .iter()
        .find(|(node, t, vis, _)| vis.get() && node.contains_point(**t, cursor))
        .map(|(_, _, _, a)| a)
    else {
        return;
    };
    pointer.consumed = true;
    let Some(player) = selection_owner(&game, &selection, &control) else {
        return;
    };
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let s = game.sim.structures();
    let rows = selection.structure_rows(&game);
    let mine: Vec<_> = rows
        .iter()
        .filter(|&&j| s.owners()[j] == player)
        .map(|&j| s.handle_at(j))
        .collect();
    let factories: Vec<_> = rows
        .iter()
        .filter(|&&j| s.owners()[j] == player && s.types()[j].def().kind.is_factory())
        .map(|&j| s.handle_at(j))
        .collect();
    let group = rows
        .iter()
        .find(|&&j| s.types()[j].def().kind.is_factory())
        .and_then(|&j| game.sim.factory_groups().get(s.factories()[j].group));
    let repeat = group.is_some_and(|g| g.repeat);
    let auto_fuse = group.map_or(0, |g| g.auto_fuse);
    let queued: Vec<UnitTypeId> = group.map(|g| g.queue.clone()).unwrap_or_default();
    let count = if shift { 5 } else { 1 };
    let kind = match action {
        Action::Build(t) => {
            if left {
                placing.stype = Some(t);
            }
            return;
        }
        Action::Queue(unit_type) if left => CommandKind::QueueUnits {
            factories,
            unit_type,
            count,
        },
        Action::Queue(unit_type) => CommandKind::DequeueUnits {
            factories,
            unit_type,
            count,
        },
        Action::Repeat => CommandKind::SetRepeat {
            factories,
            repeat: !repeat,
        },
        Action::Grid => {
            faction_panel::step_grid(&mut game, &mut selection, player);
            return;
        }
        Action::Fuse => {
            faction_panel::fuse(&mut game, &mut selection);
            return;
        }
        Action::AutoFuse => CommandKind::SetAutoFuse {
            factories,
            tier: faction_panel::next_auto_fuse(auto_fuse, left),
        },
        Action::Group => CommandKind::GroupFactories { factories },
        Action::Upgrade => CommandKind::Upgrade { structures: mine },
        Action::Clear => {
            let mut types: Vec<UnitTypeId> = queued;
            types.sort_unstable();
            types.dedup();
            for unit_type in types {
                let kind = CommandKind::DequeueUnits {
                    factories: factories.clone(),
                    unit_type,
                    count: sim::factories::MAX_QUEUE as u32,
                };
                send(&mut game, &mut selection, player, kind);
            }
            return;
        }
    };
    send(&mut game, &mut selection, player, kind);
}

/// While placing: the ghost follows the cursor; a left-click orders the
/// selected engineers to build there (Shift: queued, and placing goes
/// on); a right-click or Escape stops.
#[allow(clippy::too_many_arguments)]
fn place_structure(
    mut pointer: ResMut<UiPointer>,
    mut placing: ResMut<Placing>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &Transform)>,
    mut selection: ResMut<Selection>,
    mut game: ResMut<Game>,
    control: Res<Control>,
    mut events: MessageWriter<crate::feedback::OrderEvent>,
) {
    let Some(stype) = placing.stype else {
        return;
    };
    let engineers: Vec<usize> = {
        let units = game.sim.units();
        selection
            .unit_rows(&game)
            .into_iter()
            .filter(|&i| units.types()[i].def().is_engineer())
            .collect()
    };
    if engineers.is_empty() || keys.just_pressed(KeyCode::Escape) {
        placing.stype = None;
        return;
    }
    let Some(cursor) = window.single().ok().and_then(Window::cursor_position) else {
        return;
    };
    let (cam, transform) = *camera;
    placing.pos = ground_at(cam, transform, cursor, game.sim.heightmap());
    if pointer.over || pointer.consumed {
        return;
    }
    if mouse.just_pressed(MouseButton::Right) {
        placing.stype = None;
        pointer.consumed = true;
        return;
    }
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    pointer.consumed = true;
    let Some(pos) = placing.pos else {
        return;
    };
    let Some(player) = selection_owner(&game, &selection, &control) else {
        return;
    };
    let units = game.sim.units();
    let builders: Vec<_> = engineers
        .iter()
        .filter(|&&i| units.owners()[i] == player)
        .map(|&i| units.handle_at(i))
        .collect();
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if game.sim.check_site(player, stype, pos).is_none() {
        return;
    }
    let kind = CommandKind::Build {
        units: builders,
        structure_type: stype,
        pos,
        queue: shift,
    };
    events.write_batch(crate::feedback::OrderEvent::for_command(player, &kind, pos));
    send(&mut game, &mut selection, player, kind);
    if !shift {
        placing.stype = None;
    }
}

/// Shows the ghost over the footprint the structure would take, green if
/// the site is valid for the controlling player and red if not.
#[allow(clippy::too_many_arguments)]
fn draw_ghost(
    placing: Res<Placing>,
    game: Res<Game>,
    selection: Res<Selection>,
    control: Res<Control>,
    materials: Res<GhostMaterials>,
    ghost: Single<
        (
            &mut Transform,
            &mut Visibility,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        With<Ghost>,
    >,
    mut route: Local<faction_panel::Route>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    let (mut transform, mut visibility, mut material) = ghost.into_inner();
    let (Some(stype), Some(pos)) = (placing.stype, placing.pos) else {
        *visibility = Visibility::Hidden;
        return;
    };
    let player = selection_owner(&game, &selection, &control).unwrap_or(0);
    let def = stype.def();
    let site = game.sim.check_site(player, stype, pos);
    let (lo, hi) = match site {
        Some(fp) => fp.bounds(),
        None => {
            let half = sim::Vec2::new(def.size_m(), def.size_m()) * 0.5;
            (pos - half, pos + half)
        }
    };
    let map = game.sim.heightmap();
    let centre = (lo + hi) * 0.5;
    let corners = [
        lo,
        hi,
        sim::Vec2::new(lo.x, hi.y),
        sim::Vec2::new(hi.x, lo.y),
    ];
    let ground = corners.map(|c| map.sample(c));
    let bottom = ground.iter().copied().fold(f32::INFINITY, f32::min) - 1.0;
    let top = ground.iter().copied().fold(f32::NEG_INFINITY, f32::max) + def.height;
    let size = hi - lo;
    *transform = Transform::from_translation(Vec3::new(centre.x, bottom, -centre.y))
        .with_scale(Vec3::new(size.x, top - bottom, size.y));
    *visibility = Visibility::Visible;
    material.0 = if site.is_some() {
        materials.valid.clone()
    } else {
        materials.invalid.clone()
    };
    let colour = if site.is_some() {
        Color::srgb(0.4, 1.0, 0.5)
    } else {
        Color::srgb(1.0, 0.35, 0.3)
    };
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    if site.is_some() {
        faction_panel::draw_route(&mut route, &game.sim, player, stype, centre, &mut gizmos);
    }
    gizmos.rect(
        Isometry3d::new(Vec3::new(centre.x, top - def.height + 0.5, -centre.y), flat),
        Vec2::new(size.x, size.y),
        colour,
    );
}

/// A non-negative amount in at most five characters: one decimal below
/// 100 when `fine`, whole numbers below 10,000, then thousands (12.3k,
/// 123k) and millions.
fn compact(v: f32, fine: bool) -> String {
    let v = v.max(0.0);
    if fine && v < 99.95 {
        format!("{v:.1}")
    } else if v < 9_999.5 {
        format!("{v:.0}")
    } else {
        let (v, unit) = if v < 999_500.0 {
            (v / 1e3, 'k')
        } else {
            (v / 1e6, 'M')
        };
        if v < 99.95 {
            format!("{v:.1}{unit}")
        } else {
            format!("{v:.0}{unit}")
        }
    }
}

/// Stored, income and spending, in fixed-width columns of the
/// monospaced font, so the text keeps its width as values grow. The bar
/// beside it shows stored against capacity.
fn resource_text(stored: f32, income: f32, expense: f32) -> String {
    format!(
        "{:>5}  +{:<5} -{}",
        compact(stored, false),
        compact(income, true),
        compact(expense, true),
    )
}

/// Replaces a text only when it changes, so the layout is not redone.
fn set(text: &mut Mut<Text>, s: String) {
    if text.0 != s {
        text.0 = s;
    }
}

/// The unit count against its cap, and the structure count once it
/// nears its cap.
fn info_text(units: u32, structures: u32) -> String {
    let mut s = format!("units {units} / {}", sim::UNIT_CAP);
    if structures as f32 >= STRUCTURE_SHOWN * sim::STRUCTURE_CAP as f32 {
        let _ = write!(s, "   structures {structures} / {}", sim::STRUCTURE_CAP);
    }
    s
}

fn update_top_bar(
    game: Res<Game>,
    mut tip: ResMut<faction_panel::GridTip>,
    mut parts: Query<(&Eco, Option<&mut Node>, Option<&mut Text>)>,
) {
    for (part, node, text) in &mut parts {
        let p = match part {
            Eco::MassFill(p)
            | Eco::EnergyFill(p)
            | Eco::MassText(p)
            | Eco::EnergyText(p)
            | Eco::Info(p)
            | Eco::Stall(p)
            | Eco::Grid(p) => *p,
        };
        let Some(e) = game.sim.economy().player(p as u8) else {
            continue;
        };
        match (part, node, text) {
            (Eco::MassFill(_), Some(mut n), _) => {
                n.width = percent(100.0 * e.mass / e.mass_capacity.max(1.0));
            }
            (Eco::EnergyFill(_), Some(mut n), _) => {
                n.width = percent(100.0 * e.energy / e.energy_capacity.max(1.0));
            }
            (Eco::MassText(_), _, Some(mut t)) => {
                set(&mut t, resource_text(e.mass, e.mass_income, e.mass_expense));
            }
            (Eco::EnergyText(_), _, Some(mut t)) => {
                set(
                    &mut t,
                    resource_text(e.energy, e.energy_income, e.energy_expense),
                );
            }
            (Eco::Info(_), _, Some(mut t)) => {
                set(&mut t, info_text(e.units, e.structures));
            }
            (Eco::Stall(_), _, Some(mut t)) => {
                let mass = e.mass_demand > 0.0 && e.mass <= 1.0 && e.mass_demand > e.mass_income;
                let energy =
                    e.energy_demand > 0.0 && e.energy <= 1.0 && e.energy_demand > e.energy_income;
                let what = match (mass, energy) {
                    (true, true) => "mass and energy",
                    (false, true) => "energy",
                    _ => "mass",
                };
                let stall = if e.stalled() {
                    format!("STALL: {what} {:.0}%", e.efficiency * 100.0)
                } else {
                    String::new()
                };
                set(&mut t, stall);
            }
            (Eco::Grid(_), _, Some(mut t)) => {
                if let Some((label, text)) = faction_panel::grid_texts(&game.sim, p as u8) {
                    set(&mut t, label);
                    if tip.0 != text {
                        tip.0 = text;
                    }
                }
            }
            (Eco::Grid(_), Some(mut n), None) => {
                let shown = match game.sim.power_grid(p as u8) {
                    Some(_) => Display::Flex,
                    None => Display::None,
                };
                if n.display != shown {
                    n.display = shown;
                }
            }
            _ => {}
        }
    }
}

/// Summarises the selection: unit counts by type, or a structure's state.
fn update_selection_panel(
    game: Res<Game>,
    selection: Res<Selection>,
    mut panel: Single<&mut Visibility, With<SelectionPanel>>,
    mut text: Single<&mut Text, With<SelectionText>>,
) {
    let s = &mut text.0;
    s.clear();
    let units = game.sim.units();
    let rows = selection.unit_rows(&game);
    let structures = game.sim.structures();
    let srows = selection.structure_rows(&game);
    let shown = if rows.is_empty() && srows.is_empty() {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    if **panel != shown {
        **panel = shown;
    }
    if shown == Visibility::Hidden {
        return;
    }
    if !rows.is_empty() {
        let mut counts = [0usize; UNIT_TYPES.len()];
        let mut health = 0.0;
        let mut max = 0.0;
        let mut working = 0;
        for &i in &rows {
            let t = units.types()[i];
            counts[usize::from(t.0)] += 1;
            health += units.health()[i];
            max += t.def().health;
            working += usize::from(!units.work()[i].is_idle());
        }
        let _ = writeln!(
            s,
            "{} units, health {:.0}%",
            rows.len(),
            100.0 * health / max
        );
        let mut listed = 0;
        for (k, &n) in counts.iter().enumerate() {
            if n > 0 && listed < 6 {
                let _ = writeln!(s, "  {n} x {}", UNIT_TYPES[k].name);
                listed += 1;
            }
        }
        let engineers = rows
            .iter()
            .filter(|&&i| units.types()[i].def().is_engineer())
            .count();
        if engineers > 0 {
            let _ = write!(s, "{engineers} engineers, {working} working");
        }
        faction_panel::fusing_text(s, &game.sim, &rows);
        // Transports: passengers aboard and slots used.
        let carried = game.sim.transports();
        let (mut transports, mut passengers, mut used, mut slots) = (0, 0, 0, 0);
        for &i in &rows {
            let def = units.types()[i].def();
            if def.is_transport() {
                transports += 1;
                slots += u32::from(def.capacity);
                if let Some(e) = carried.get(units.ids()[i]) {
                    passengers += e.cargo.len();
                    used += e.used_slots();
                }
            }
        }
        if transports > 0 {
            if engineers > 0 {
                s.push('\n');
            }
            let _ = write!(
                s,
                "{transports} transports, {passengers} passengers aboard ({used} of {slots} slots)"
            );
        }
        if listed == 1
            && let Some(k) = counts.iter().position(|&n| n > 0)
        {
            s.push_str(&unit_stat_lines(UnitTypeId(k as u8)));
            let i = rows[0];
            let (owner, h) = (units.owners()[i], units.handle_at(i));
            if let Some(l) = faction_panel::gun_label(&game.sim, owner, h) {
                let _ = write!(s, "\n{l}");
            }
        }
        return;
    }
    let j = srows[0];
    let def = structures.types()[j].def();
    if srows.len() > 1 {
        let _ = writeln!(s, "{} structures; first:", srows.len());
    }
    let _ = writeln!(
        s,
        "{}   health {:.0} / {:.0}",
        def.name,
        structures.health()[j],
        def.health
    );
    let build = structures.build_progress()[j];
    if build < 1.0 {
        let _ = writeln!(s, "under construction: {:.0}%", build * 100.0);
    } else if def.assembles.is_some() {
        s.push_str("finished: waits for a free unit slot\n");
    }
    let (owner, handle) = (structures.owners()[j], structures.handle_at(j));
    if let Some(l) = faction_panel::link_label(&game.sim, owner, handle) {
        let _ = writeln!(s, "{l}");
    }
    if let Some(u) = structures.upgrades()[j] {
        let _ = writeln!(s, "upgrading: {:.0}%", u * 100.0);
    }
    if def.mass_income > 0.0 || def.energy_income > 0.0 {
        let _ = writeln!(
            s,
            "produces {} mass/s, {} energy/s",
            def.mass_income, def.energy_income
        );
    }
    if def.mass_storage > 0.0 || def.energy_storage > 0.0 {
        let _ = writeln!(
            s,
            "stores {:.0} mass, {:.0} energy",
            def.mass_storage, def.energy_storage
        );
    }
    if let Some(w) = def.weapons.first() {
        let _ = writeln!(s, "weapon range {:.0} m, {:.0} dps", w.range, w.dps());
    }
    if def.radar > 0.0 {
        let paid = game
            .sim
            .economy()
            .player(structures.owners()[j])
            .is_some_and(|e| e.upkeep_paid);
        let _ = writeln!(
            s,
            "radar {:.0} m, vision {:.0} m, upkeep {:.0} energy/s{}",
            def.radar,
            def.vision,
            def.energy_upkeep,
            if build >= 1.0 && !paid {
                "   DARK: no energy"
            } else {
                ""
            }
        );
    } else if def.vision > 0.0 {
        let _ = writeln!(s, "vision {:.0} m", def.vision);
    }
}

/// What the command panel shows; it is rebuilt when this changes.
#[derive(Resource, Default, Clone, PartialEq, Debug)]
enum PanelKey {
    #[default]
    None,
    Build {
        faction: Faction,
        tier: u8,
    },
    Factory {
        faction: Faction,
        kind: StructureKind,
        upgrade: Option<StructureTypeId>,
    },
    /// Units that can fuse.
    Fuse,
    Upgrade {
        to: StructureTypeId,
    },
}

/// The panel the selection calls for: the build menu for engineers, the
/// Fuse button for units that can fuse, the factory panel for factories, an upgrade button for other structures
/// that upgrade.
fn panel_for(game: &Game, selection: &Selection, control: &Control) -> PanelKey {
    let units = game.sim.units();
    let s = game.sim.structures();
    let owner = selection_owner(game, selection, control);
    let own = |o: u8| owner == Some(o);
    let faction = owner.map_or(Faction::default(), |o| game.sim.faction(o));
    let tier = selection
        .unit_rows(game)
        .into_iter()
        .filter(|&i| own(units.owners()[i]) && units.types()[i].def().is_engineer())
        .map(|i| units.types()[i].def().tier)
        .max();
    if let Some(tier) = tier {
        return PanelKey::Build { faction, tier };
    }
    if !selection.ids.is_empty() {
        let fuses = (selection.unit_rows(game).into_iter())
            .any(|i| own(units.owners()[i]) && units.types()[i].def().fuses_into.is_some());
        return if fuses {
            PanelKey::Fuse
        } else {
            PanelKey::None
        };
    }
    let rows: Vec<usize> = selection
        .structure_rows(game)
        .into_iter()
        .filter(|&j| own(s.owners()[j]) && s.is_complete(j))
        .collect();
    let Some(&first) = rows.first() else {
        return PanelKey::None;
    };
    let def = s.types()[first].def();
    let upgrade = rows.iter().find_map(|&j| s.types()[j].def().upgrade_to);
    match def.kind {
        kind if kind.is_factory() => PanelKey::Factory {
            faction,
            kind,
            upgrade,
        },
        _ => def
            .upgrade_to
            .map_or(PanelKey::None, |to| PanelKey::Upgrade { to }),
    }
}

fn button(parent: &mut ChildSpawnerCommands, action: Action, label: &str) {
    parent
        .spawn((
            action,
            Node {
                width: px(128),
                min_height: px(32),
                padding: UiRect {
                    left: px(5),
                    right: px(20),
                    top: px(4),
                    bottom: px(4),
                },
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(BUTTON),
        ))
        .with_children(|b| {
            b.spawn((Text::new(capitalised(label)), font(12.0), TextColor(BRIGHT)));
            if let Action::Queue(t) = action {
                b.spawn((
                    Text::default(),
                    font(12.0),
                    TextColor(Color::srgb(0.5, 0.9, 1.0)),
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(2),
                        right: px(4),
                        ..default()
                    },
                    Live::Count(t),
                ));
            }
        });
}

fn rebuild_command_panel(
    mut commands: Commands,
    game: Res<Game>,
    selection: Res<Selection>,
    control: Res<Control>,
    mut key: ResMut<PanelKey>,
    mut tip: ResMut<UpgradeTip>,
    panel: Single<(Entity, &mut Visibility), With<CommandPanel>>,
) {
    let new = panel_for(&game, &selection, &control);
    if *key == new {
        return;
    }
    *key = new.clone();
    tip.0 = match new {
        PanelKey::Upgrade { to } => Some(to),
        _ => None,
    };
    let (entity, mut visibility) = panel.into_inner();
    commands.entity(entity).despawn_children();
    *visibility = if new == PanelKey::None {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    let row = || Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: px(5),
        row_gap: px(5),
        align_items: AlignItems::Center,
        ..default()
    };
    commands.entity(entity).with_children(|panel| match new {
        PanelKey::None => {}
        PanelKey::Build { faction, tier } => {
            for t in 1..=tier {
                panel.spawn(row()).with_children(|r| {
                    r.spawn((Text::new(format!("T{t}")), font(13.0), TextColor(DIM)));
                    for stype in faction.structures().filter(|s| s.def().tier == t) {
                        button(r, Action::Build(stype), stype.def().name);
                    }
                });
            }
            faction_panel::spawn(panel, faction, Place::BuildMenu);
        }
        PanelKey::Fuse => faction_panel::fuse_button(panel),
        PanelKey::Factory {
            faction,
            kind,
            upgrade,
        } => {
            panel.spawn((
                Text::default(),
                font(13.0),
                TextColor(BRIGHT),
                Live::Header,
                Node {
                    max_width: px(1220),
                    ..default()
                },
            ));
            let made = |id: UnitTypeId, t: u8| id.def().tier == t && kind.makes(id.def().layer);
            for t in 1..=3u8 {
                if !faction.units().any(|id| made(id, t)) {
                    continue;
                }
                panel.spawn(row()).with_children(|r| {
                    r.spawn((Text::new(format!("T{t}")), font(13.0), TextColor(DIM)));
                    for id in faction.units() {
                        if made(id, t) {
                            button(r, Action::Queue(id), id.def().name);
                        }
                    }
                });
            }
            panel.spawn(row()).with_children(|r| {
                r.spawn((
                    Action::Repeat,
                    Node {
                        padding: UiRect::axes(px(8), px(5)),
                        ..default()
                    },
                    BackgroundColor(BUTTON),
                    children![(
                        Text::default(),
                        font(12.0),
                        TextColor(BRIGHT),
                        Live::RepeatLabel
                    )],
                ));
                for (action, label) in [(Action::Group, "Group"), (Action::Clear, "Clear")] {
                    r.spawn((
                        action,
                        Node {
                            padding: UiRect::axes(px(8), px(5)),
                            ..default()
                        },
                        BackgroundColor(BUTTON),
                        children![(Text::new(label), font(12.0), TextColor(BRIGHT))],
                    ));
                }
                if upgrade.is_some() {
                    r.spawn((
                        Action::Upgrade,
                        Node {
                            padding: UiRect::axes(px(8), px(5)),
                            ..default()
                        },
                        BackgroundColor(BUTTON),
                        children![(
                            Text::default(),
                            font(12.0),
                            TextColor(BRIGHT),
                            Live::UpgradeLabel
                        )],
                    ));
                }
            });
            panel.spawn((
                Text::default(),
                font(12.0),
                TextColor(Color::srgb(0.75, 0.85, 0.95)),
                Live::Queue,
                Node {
                    max_width: px(1220),
                    ..default()
                },
            ));
            faction_panel::spawn(panel, faction, Place::Factory);
        }
        PanelKey::Upgrade { to } => {
            let def = to.def();
            panel.spawn(row()).with_children(|r| {
                r.spawn((
                    Action::Upgrade,
                    Node {
                        padding: UiRect::axes(px(8), px(5)),
                        ..default()
                    },
                    BackgroundColor(BUTTON),
                    children![(
                        Text::new(format!("Upgrade to {}", def.name)),
                        font(12.0),
                        TextColor(BRIGHT)
                    )],
                ));
            });
        }
    });
}

/// Updates the factory panel: the group's state and queue, queue counts
/// on the buttons, and the repeat and upgrade labels. Buttons for units
/// above the group's tier are dimmed; their orders wait for an upgrade.
#[allow(clippy::type_complexity)]
fn update_command_panel(
    game: Res<Game>,
    selection: Res<Selection>,
    key: Res<PanelKey>,
    mut tip: ResMut<UpgradeTip>,
    mut live: Query<(&Live, &mut Text)>,
    mut buttons: Query<(&Action, &mut BackgroundColor)>,
) {
    let PanelKey::Factory { .. } = *key else {
        return;
    };
    let s = game.sim.structures();
    let rows = selection.structure_rows(&game);
    let Some(&first) = rows.iter().find(|&&j| s.types()[j].def().kind.is_factory()) else {
        return;
    };
    let gid = s.factories()[first].group;
    let Some(group) = game.sim.factory_groups().get(gid) else {
        return;
    };
    let members: Vec<usize> = (0..s.len())
        .filter(|&j| s.factories()[j].group == gid && s.owners()[j] == s.owners()[first])
        .collect();
    let top_tier = members
        .iter()
        .filter(|&&j| s.is_complete(j))
        .map(|&j| s.types()[j].def().tier)
        .max()
        .unwrap_or(0);
    let def = s.types()[first].def();
    let next = rows.iter().find_map(|&j| s.types()[j].def().upgrade_to);
    if tip.0 != next {
        tip.0 = next;
    }
    for (live, mut text) in &mut live {
        let t = &mut text.0;
        match live {
            Live::Header => {
                t.clear();
                let _ = write!(
                    t,
                    "{} group {gid}, {} {}, T{top_tier}",
                    match def.kind {
                        StructureKind::Nest => "Nest",
                        StructureKind::AirFactory => "Air",
                        _ => "Land",
                    },
                    members.len(),
                    match (def.kind, members.len()) {
                        (StructureKind::Nest, 1) => "nest",
                        (StructureKind::Nest, _) => "nests",
                        (_, 1) => "factory",
                        _ => "factories",
                    },
                );
                t.push('\n');
                for (k, &j) in members.iter().enumerate().take(8) {
                    let f = &s.factories()[j];
                    let tier = s.types()[j].def().tier;
                    let sep = if k > 0 { "   " } else { "" };
                    let _ = match (s.upgrades()[j], f.current) {
                        (Some(u), _) => write!(t, "{sep}T{tier}: upgrading {:.0}%", u * 100.0),
                        (None, Some(c)) => write!(
                            t,
                            "{sep}T{tier}: {} {:.0}%",
                            c.def().name,
                            f.progress * 100.0
                        ),
                        (None, None) if !s.is_complete(j) => write!(t, "{sep}T{tier}: being built"),
                        (None, None) => write!(t, "{sep}T{tier}: idle"),
                    };
                    let owner = s.owners()[j];
                    t.push_str(&faction_panel::line_label(&game.sim, owner, s.handle_at(j)));
                }
                if members.len() > 8 {
                    let _ = write!(t, "   and {} more", members.len() - 8);
                }
            }
            Live::Queue => {
                t.clear();
                t.push_str("Queue: ");
                let mut runs: Vec<(UnitTypeId, usize)> = Vec::new();
                for &u in &group.queue {
                    match runs.last_mut() {
                        Some((last, n)) if *last == u => *n += 1,
                        _ => runs.push((u, 1)),
                    }
                }
                for (k, (u, n)) in runs.iter().enumerate().take(12) {
                    let _ = write!(t, "{}{} x{n}", if k > 0 { ", " } else { "" }, u.def().name);
                }
                if runs.len() > 12 {
                    t.push_str(", ...");
                }
                if group.queue.is_empty() {
                    t.push_str("empty");
                }
            }
            Live::Count(u) => {
                let n = group.queue.iter().filter(|&&q| q == *u).count();
                t.clear();
                if n > 0 {
                    let _ = write!(t, "{n}");
                }
            }
            Live::RepeatLabel => {
                t.clear();
                let _ = write!(t, "Repeat {}", if group.repeat { "on" } else { "off" });
            }
            Live::AutoFuseLabel => {
                t.clear();
                t.push_str(faction_panel::auto_fuse_label(group.auto_fuse));
            }
            Live::UpgradeLabel => {
                t.clear();
                if let Some(to) = next {
                    let _ = write!(t, "Upgrade to T{}", to.def().tier);
                }
            }
        }
    }
    for (action, mut bg) in &mut buttons {
        bg.0 = match action {
            Action::Queue(u) if u.def().tier > top_tier => BUTTON_LOCKED,
            Action::Repeat if group.repeat => BUTTON_ON,
            Action::AutoFuse if group.auto_fuse > 0 => BUTTON_ON,
            _ => BUTTON,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_shows_time_speed_and_pause() {
        assert_eq!(clock_text(0, 1.0, false), "0:00");
        assert_eq!(clock_text(6_015, 0.5, false), "10:01  0.5x");
        assert_eq!(clock_text(600, 1.0, true), "1:00  PAUSED");
        assert_eq!(clock_text(36_000 + 610, 8.0, true), "1:01:01  8x  PAUSED");
    }

    #[test]
    fn the_top_bar_says_only_what_matters() {
        assert_eq!(info_text(56, 68), "units 56 / 2000");
        let near = (STRUCTURE_SHOWN * sim::STRUCTURE_CAP as f32) as u32;
        assert_eq!(
            info_text(56, near),
            format!(
                "units 56 / 2000   structures {near} / {}",
                sim::STRUCTURE_CAP
            )
        );
        assert_eq!(idle_text(0), "");
        assert_eq!(idle_text(1), "1 idle engineer");
        assert_eq!(idle_text(3), "3 idle engineers");
        assert_eq!(resource_text(4_500.0, 23.5, 212.0), " 4500  +23.5  -212");
    }

    #[test]
    fn hints_say_what_to_click() {
        assert_eq!(hint_text(None, false, None), "");
        assert!(hint_text(Some(Mode::Patrol), false, None).starts_with("Patrol: right-click"));
        assert!(hint_text(Some(Mode::Ferry), false, None).contains("pick-up"));
        assert!(hint_text(Some(Mode::Ferry), true, None).contains("drop-off"));
        let place = hint_text(
            Some(Mode::Guard),
            false,
            Some(StructureTypeId::MASS_EXTRACTOR_T1),
        );
        assert!(place.starts_with("Place "), "{place}");
        let up = upgrade_stats(StructureTypeId::MASS_EXTRACTOR_T1.def().upgrade_to.unwrap());
        assert!(up.contains("cost") && up.contains(" s,"), "{up}");
    }

    #[test]
    fn tooltips_name_types_by_slug() {
        assert_eq!(
            TipType::parse("light-tank"),
            Some(TipType::Unit(UnitTypeId::LIGHT_TANK))
        );
        assert_eq!(
            TipType::parse("T1-Mass-Extractor"),
            Some(TipType::Structure(StructureTypeId::MASS_EXTRACTOR_T1))
        );
        assert_eq!(TipType::parse("battleship"), None);
    }

    #[test]
    fn stats_list_what_matters() {
        let tank = UnitTypeId::LIGHT_TANK.def();
        let s = unit_stats(UnitTypeId::LIGHT_TANK);
        let w = &tank.weapons[0];
        for part in [
            format!("(T{})", tank.tier),
            format!("health {:.0}", tank.health),
            format!("speed {:.0} m/s", tank.max_speed),
            format!("{}: {:.0} m, {:.0} dps", w.name, w.range, w.dps()),
            format!("cost {:.0} mass, {:.0} energy", tank.mass, tank.energy),
            format!("build time {:.0} s", tank.build_time),
        ] {
            assert!(s.contains(&part), "{part:?} missing from {s:?}");
        }
        assert!(s.starts_with(|c: char| c.is_uppercase()));
        // A tier 4 unit is bought as a site, which shows the unit's stats.
        let s = structure_stats(StructureTypeId::SIEGE_WALKER_SITE);
        assert!(s.starts_with("Siege walker (T4)"), "{s}");
        assert!(s.contains("personal shield"), "{s}");
        assert!(s.contains("built in the open by T3 engineers"), "{s}");
        assert!(!s.contains("factory"), "{s}");
        // Anti-air says so.
        assert!(unit_stats(UnitTypeId::MOBILE_AA).contains("air only"));
        // The commander has no cost or build time.
        assert!(!unit_stats(UnitTypeId::COMMANDER).contains("cost"));
        for t in StructureTypeId::buildable() {
            let d = t.def();
            let s = structure_stats(t);
            assert!(s.contains(&format!("health {:.0}", d.health)), "{s}");
            assert!(s.contains("build time"), "{s}");
            if let Some(w) = d.weapons.first() {
                assert!(s.contains(&format!("{:.0} dps", w.dps())), "{s}");
            }
        }
    }

    #[test]
    fn amounts_are_compact() {
        assert_eq!(compact(0.0, true), "0.0");
        assert_eq!(compact(12.34, true), "12.3");
        assert_eq!(compact(99.96, true), "100");
        assert_eq!(compact(1_234.0, true), "1234");
        assert_eq!(compact(9_999.6, false), "10.0k");
        assert_eq!(compact(21_000.0, false), "21.0k");
        assert_eq!(compact(123_456.0, false), "123k");
        assert_eq!(compact(999_600.0, false), "1.0M");
        assert_eq!(compact(-0.01, true), "0.0");
    }

    #[test]
    fn resource_text_keeps_its_width() {
        let mut values = vec![0.0f32, 0.04, 9.95, 99.94, 99.96, 999.5, 9_999.4];
        let mut v = 1.0f32;
        while v < 1e9 {
            values.extend([v, v * 0.9999]);
            v *= 3.7;
        }
        for &a in &values {
            for &b in &values {
                let s = resource_text(a, b, a);
                assert!(s.chars().count() <= 20, "{s:?} is too wide");
            }
        }
    }
}
