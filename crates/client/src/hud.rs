//! Heads-up display and time controls.

use std::fmt::Write;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use sim::PhaseTimings;

use crate::Game;
use crate::camera::RtsCamera;
use crate::demo::UNIT_CAP;
use crate::overlay::Overlays;
use crate::select::Selection;
use crate::view::{PLAYER_COLOURS, UnitViews};

/// Simulation speeds that `+` and `-` step through.
const SPEEDS: [f32; 5] = [0.5, 1.0, 2.0, 4.0, 8.0];
const NORMAL_SPEED: usize = 1;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Speed(NORMAL_SPEED))
            .add_systems(Startup, spawn_hud)
            .add_systems(Update, (time_controls, update_hud).chain());
    }
}

/// Index into [`SPEEDS`].
#[derive(Resource)]
struct Speed(usize);

#[derive(Component)]
struct HudText;

#[derive(Component)]
struct PlayerText(usize);

fn spawn_hud(mut commands: Commands) {
    let font = |size: f32| TextFont {
        font_size: FontSize::Px(size),
        ..default()
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(10),
                left: px(10),
                padding: UiRect::all(px(8)),
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|hud| {
            hud.spawn((
                Text::new("Strategos - scripted demo"),
                font(16.0),
                TextColor(Color::WHITE),
            ));
            for (p, colour) in PLAYER_COLOURS.iter().enumerate() {
                hud.spawn((
                    Text::default(),
                    font(14.0),
                    TextColor(*colour),
                    PlayerText(p),
                ));
            }
            hud.spawn((
                Text::default(),
                font(14.0),
                TextColor(Color::srgb(0.9, 0.9, 0.9)),
                HudText,
            ));
            hud.spawn((
                Text::new(
                    "WASD/arrows/edges pan | wheel zoom | left-click/drag select | \
                     right-click move, or attack a unit | Q then right-click, or \
                     Ctrl+right-click: attack-move\n\
                     Space pause | +/- speed | . step | F1-F3 overlays",
                ),
                font(12.0),
                TextColor(Color::srgb(0.65, 0.65, 0.65)),
            ));
        });
}

/// Space pauses, `+` and `-` change speed, `.` steps one tick while paused.
fn time_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut virt: ResMut<Time<Virtual>>,
    mut speed: ResMut<Speed>,
    mut game: ResMut<Game>,
) {
    if keys.just_pressed(KeyCode::Space) {
        virt.toggle();
    }
    if keys.any_just_pressed([KeyCode::Equal, KeyCode::NumpadAdd]) {
        speed.0 = (speed.0 + 1).min(SPEEDS.len() - 1);
    }
    if keys.any_just_pressed([KeyCode::Minus, KeyCode::NumpadSubtract]) {
        speed.0 = speed.0.saturating_sub(1);
    }
    if speed.is_changed() {
        virt.set_relative_speed(SPEEDS[speed.0]);
    }
    if keys.just_pressed(KeyCode::Period) && virt.is_paused() {
        game.step();
    }
}

#[allow(clippy::too_many_arguments)]
fn update_hud(
    game: Res<Game>,
    overlays: Res<Overlays>,
    views: Res<UnitViews>,
    selection: Res<Selection>,
    rts: Res<RtsCamera>,
    virt: Res<Time<Virtual>>,
    speed: Res<Speed>,
    diagnostics: Res<DiagnosticsStore>,
    mut text: Single<&mut Text, With<HudText>>,
    mut players: Query<(&mut Text, &PlayerText), Without<HudText>>,
) {
    let tick = game.sim.current_tick();
    let secs = tick as f32 * sim::TICK_SECONDS;
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let stats = &game.demo.stats;
    for (mut t, &PlayerText(p)) in &mut players {
        t.0 = format!(
            "Player {} ({}): {} units incl. {} aircraft (cap {UNIT_CAP}), {} lost, {} waves",
            p + 1,
            ["blue", "red"][p],
            views.counts[p],
            views.aircraft[p],
            stats.losses[p],
            stats.waves[p],
        );
    }
    let s = &mut text.0;
    s.clear();
    let _ = writeln!(
        s,
        "Tick {tick}   game time {}:{:04.1}   speed {}x{}",
        (secs / 60.0) as u32,
        secs % 60.0,
        SPEEDS[speed.0],
        if virt.is_paused() { "   PAUSED" } else { "" },
    );
    let _ = writeln!(
        s,
        "Sim tick {:.2} ms last, {:.2} ms mean (budget 100 ms)   demo driver {:.2} ms",
        game.last_tick.as_secs_f64() * 1e3,
        game.mean_tick().as_secs_f64() * 1e3,
        game.last_demo.as_secs_f64() * 1e3,
    );
    let _ = write!(s, "Phases, mean ms:");
    for (k, (name, d)) in PhaseTimings::NAMES
        .iter()
        .zip(game.mean_phases())
        .enumerate()
    {
        if k == PhaseTimings::COUNT / 2 {
            let _ = write!(s, "\n               ");
        }
        let _ = write!(s, "  {name} {:.2}", d.as_secs_f64() * 1e3);
    }
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "{} projectiles in flight   {} beams   {} wrecks   {} shots fired",
        game.sim.projectiles().len(),
        game.sim.beams().len(),
        game.sim.wrecks().len(),
        game.sim.stats().shots,
    );
    let _ = writeln!(
        s,
        "{} structures   {} groups   {} flow fields cached",
        game.sim.structures().len(),
        game.sim.groups().as_slice().len(),
        game.sim.cached_flow_fields(),
    );
    let _ = writeln!(
        s,
        "{fps:.0} fps   {} units with a target   camera {:.0} m ({})",
        stats.in_contact,
        rts.dist,
        if rts.is_strategic() {
            "strategic: icons, no effects"
        } else {
            "close: meshes and effects"
        },
    );
    let _ = writeln!(
        s,
        "{} selected   {} orders issued{}",
        selection.ids.len(),
        selection.orders,
        if selection.attack_move {
            "   ATTACK-MOVE: right-click a target point"
        } else {
            ""
        },
    );
    let _ = write!(s, "Overlays:");
    for ((key, _, label), on) in Overlays::KEYS.iter().zip(overlays.as_array()) {
        let _ = write!(s, "  {key} {label} [{}]", if on { "on" } else { "off" });
    }
}
