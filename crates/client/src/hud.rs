//! Heads-up display, time controls, the replay and save status line, and
//! the banner that announces the end of the match.

use std::fmt::Write;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use sim::PhaseTimings;

use crate::Game;
use crate::camera::RtsCamera;
use crate::intel::{Coverage, Viewpoint};
use crate::overlay::Overlays;
use crate::select::{Mode, Selection};
use crate::ui::{BAR_ROW_PX, Control};
use crate::view::{PLAYERS, UnitViews, player_colour, player_name};
use sim::UNIT_CAP;

/// Simulation speeds that `+` and `-` step through.
const SPEEDS: [f32; 5] = [0.5, 1.0, 2.0, 4.0, 8.0];
const NORMAL_SPEED: usize = 1;
/// Ticks that `[` and `]` seek a replay by: 30 s.
const SEEK_TICKS: u32 = 300;
/// How long a notice stays on the status line, in seconds.
const NOTICE_SECS: f32 = 5.0;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Speed(NORMAL_SPEED))
            .add_systems(Startup, (spawn_hud, spawn_banner, spawn_status))
            .add_systems(
                Update,
                (
                    time_controls,
                    toggle_hud,
                    update_hud,
                    update_banner,
                    update_status,
                )
                    .chain()
                    .in_set(crate::link::UsesGame),
            );
    }
}

/// Index into [`SPEEDS`].
#[derive(Resource)]
struct Speed(usize);

#[derive(Component)]
struct HudText;

/// The debug HUD's root, which F4 shows and hides.
#[derive(Component)]
struct HudRoot;

/// F4 shows or hides the debug HUD.
fn toggle_hud(keys: Res<ButtonInput<KeyCode>>, mut hud: Single<&mut Visibility, With<HudRoot>>) {
    if keys.just_pressed(KeyCode::F4) {
        **hud = match **hud {
            Visibility::Hidden => Visibility::Inherited,
            _ => Visibility::Hidden,
        };
    }
}

#[derive(Component)]
struct PlayerText(usize);

fn spawn_hud(
    mut commands: Commands,
    control: Res<Control>,
    options: Res<crate::Options>,
    game: Res<Game>,
) {
    let rows = control.bar_rows() as f32;
    let font = |size: f32| TextFont {
        font_size: FontSize::Px(size),
        ..default()
    };
    commands
        .spawn((
            HudRoot,
            if control.player.is_some() || options.no_hud {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            },
            Node {
                position_type: PositionType::Absolute,
                top: px(rows * BAR_ROW_PX + 14.0),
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
                Text::new(game.title(control.player)),
                font(16.0),
                TextColor(Color::WHITE),
            ));
            for p in 0..game.players {
                hud.spawn((
                    Text::default(),
                    font(14.0),
                    TextColor(player_colour(p as u8)),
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
                     right-click: move, attack, reclaim a wreck, repair, rally\n\
                     Q attack-move | R area reclaim | T reclaim patrol | Shift queues | \
                     Space pause | +/- speed | . step | F1-F3 overlays | F4 this panel | \
                     F5 vision and radar coverage | V viewpoint (spectator) | ? all keys\n\
                     F6 save | F9 load | replays: [ and ] seek 30 s, Home restarts, \
                     End skips to the end | M sound | PageUp/PageDown volume",
                ),
                font(12.0),
                TextColor(Color::srgb(0.65, 0.65, 0.65)),
            ));
        });
}

/// Space pauses, `+` and `-` change speed, `.` steps one tick while
/// paused. In a replay, `[` and `]` seek 30 s, Home restarts and End skips
/// to the end.
fn time_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut virt: ResMut<Time<Virtual>>,
    mut speed: ResMut<Speed>,
    mut game: ResMut<Game>,
    mut stale: ResMut<crate::frame::FrameStale>,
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
        *stale = crate::frame::FrameStale::Stepped;
    }
    if game.is_replay() {
        let tick = game.sim.current_tick();
        let to = if keys.just_pressed(KeyCode::BracketLeft) {
            Some(tick.saturating_sub(SEEK_TICKS))
        } else if keys.just_pressed(KeyCode::BracketRight) {
            Some(tick.saturating_add(SEEK_TICKS))
        } else if keys.just_pressed(KeyCode::Home) {
            Some(0)
        } else if keys.just_pressed(KeyCode::End) {
            Some(u32::MAX)
        } else {
            None
        };
        if let Some(to) = to {
            game.seek(to);
            *stale = crate::frame::FrameStale::Reset;
        }
    }
}

/// The status line at the top right: replay progress, a divergence
/// warning, and save and load notices.
#[derive(Component)]
struct StatusRoot;

#[derive(Component)]
struct StatusText;

#[derive(Component)]
struct WarningText;

fn spawn_status(mut commands: Commands, control: Res<Control>) {
    let rows = control.bar_rows() as f32;
    let font = TextFont {
        font_size: FontSize::Px(16.0),
        ..default()
    };
    commands
        .spawn((
            StatusRoot,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                top: px(rows * BAR_ROW_PX + 14.0),
                right: px(10),
                padding: UiRect::all(px(8)),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::End,
                row_gap: px(2),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|s| {
            s.spawn((
                Text::default(),
                font.clone(),
                TextColor(Color::WHITE),
                StatusText,
            ));
            s.spawn((
                Text::default(),
                font,
                TextColor(Color::srgb(1.0, 0.35, 0.3)),
                WarningText,
            ));
        });
}

/// Minutes and seconds of game time at `tick`.
fn clock(tick: u32) -> String {
    let secs = tick / sim::TICK_RATE_HZ;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn update_status(
    game: Res<Game>,
    virt: Res<Time<Virtual>>,
    mut root: Single<&mut Visibility, With<StatusRoot>>,
    mut status: Single<&mut Text, (With<StatusText>, Without<WarningText>)>,
    mut warning: Single<&mut Text, (With<WarningText>, Without<StatusText>)>,
) {
    let mut line = String::new();
    let mut warn = String::new();
    if let Some((start, end, divergence)) = game.replay_status() {
        let tick = game.sim.current_tick();
        let done = f64::from(tick - start) / f64::from((end - start).max(1));
        let _ = write!(
            line,
            "REPLAY  {} / {}  ({:.0}%){}",
            clock(tick),
            clock(end),
            done * 100.0,
            if tick >= end {
                "  END"
            } else if virt.is_paused() {
                "  PAUSED"
            } else {
                ""
            }
        );
        if let Some(d) = divergence {
            warn = format!(
                "DIVERGED at tick {} ({}): this build does not reproduce the recording",
                d.tick,
                clock(d.tick)
            );
        }
    }
    if let Some((notice, at)) = &game.notice
        && at.elapsed().as_secs_f32() < NOTICE_SECS
    {
        if !line.is_empty() {
            line.push('\n');
        }
        line.push_str(notice);
    }
    let shown = if line.is_empty() && warn.is_empty() {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    if **root != shown {
        **root = shown;
    }
    if status.0 != line {
        status.0 = line;
    }
    if warning.0 != warn {
        warning.0 = warn;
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
    viewpoint: Res<Viewpoint>,
    coverage: Res<Coverage>,
    control: Res<Control>,
    mut text: Single<&mut Text, With<HudText>>,
    mut players: Query<(&mut Text, &PlayerText), Without<HudText>>,
) {
    let tick = game.sim.current_tick();
    let secs = tick as f32 * sim::TICK_SECONDS;
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let stats = &game.survey;
    let seen_tiers = viewpoint.0.map(|me| seen_factory_tiers(&game.sim, me));
    for (mut t, &PlayerText(p)) in &mut players {
        let k = p.min(PLAYERS - 1);
        let who = match game.player_kind(p as u8) {
            crate::PlayerKind::Human if game.is_replay() => " human".to_owned(),
            crate::PlayerKind::Human => " you".to_owned(),
            crate::PlayerKind::Ai(d) => format!(" AI {}", d.name()),
            crate::PlayerKind::Scripted => String::new(),
            crate::PlayerKind::Idle => " idle".to_owned(),
        };
        let defeated = if game.sim.match_state().is_defeated(p as u8) {
            ", defeated"
        } else {
            ""
        };
        // Through a player's eyes, an enemy shows only what that player
        // has seen: the units in vision, and no losses or waves.
        if let Some(tiers) = &seen_tiers
            && viewpoint.0 != Some(p as u8)
        {
            let tier = match tiers.get(p).copied().unwrap_or(0) {
                0 => "no factories seen".to_owned(),
                n => format!("T{n} factories seen"),
            };
            t.0 = format!(
                "Player {} ({}{who}): {tier}, {} units seen incl. {} aircraft{defeated}",
                p + 1,
                player_name(p as u8),
                views.counts[k],
                views.aircraft[k],
            );
            continue;
        }
        let waves = game
            .waves(p)
            .map_or(String::new(), |w| format!(", {w} waves"));
        t.0 = format!(
            "Player {} ({}{who}): T{} factories, {} units incl. {} aircraft (cap {UNIT_CAP}), \
             {} lost{waves}{defeated}",
            p + 1,
            player_name(p as u8),
            stats.tier[p],
            views.counts[k],
            views.aircraft[k],
            stats.losses[p],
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
        "Sim tick {:.2} ms last, {:.2} ms mean (budget 100 ms)   {} {:.2} ms{}",
        game.last_tick.as_secs_f64() * 1e3,
        game.mean_tick().as_secs_f64() * 1e3,
        game.driver_name(),
        game.last_driver.as_secs_f64() * 1e3,
        game.ai_times(),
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
        match selection.mode {
            Some(Mode::AttackMove) => "   ATTACK-MOVE: right-click a target point",
            Some(Mode::Patrol) => "   PATROL: right-click the far end",
            Some(Mode::Guard) => "   GUARD: right-click a unit or structure of yours",
            Some(Mode::AreaReclaim) => "   AREA RECLAIM: right-click the centre",
            Some(Mode::PatrolReclaim) => "   RECLAIM PATROL: right-click the far end",
            Some(Mode::Unload) => "   UNLOAD: right-click where to set down",
            Some(Mode::Ferry) if selection.ferry_pickup.is_none() => {
                "   FERRY: right-click the pick-up point"
            }
            Some(Mode::Ferry) => "   FERRY: right-click the drop-off point",
            None => "",
        },
    );
    let _ = writeln!(
        s,
        "Viewpoint: {}{}   F5 coverage [{}]",
        viewpoint.label(),
        if control.player.is_none() {
            " (V cycles)"
        } else {
            ""
        },
        if coverage.0 { "on" } else { "off" },
    );
    let _ = write!(s, "Overlays:");
    for ((key, _, label), on) in Overlays::KEYS.iter().zip(overlays.as_array()) {
        let _ = write!(s, "  {key} {label} [{}]", if on { "on" } else { "off" });
    }
}

/// The highest tier of finished factory that player `me` sees or
/// remembers for each player, 0 for none.
fn seen_factory_tiers(sim: &sim::Sim, me: u8) -> Vec<u8> {
    let view = sim.view_for(me);
    let mut tiers = vec![0u8; PLAYERS];
    let seen = view
        .enemy_structures()
        .map(|s| (s.owner, s.stype, s.build))
        .chain(view.ghosts().map(|g| (g.owner, g.stype, g.build)));
    for (owner, stype, build) in seen {
        let def = stype.def();
        if let Some(t) = tiers.get_mut(usize::from(owner))
            && def.kind.is_factory()
            && build >= 1.0
        {
            *t = (*t).max(def.tier);
        }
    }
    tiers
}

/// The end-of-match banner's root and its two lines.
#[derive(Component)]
struct Banner;

#[derive(Component)]
struct BannerTitle;

#[derive(Component)]
struct BannerDetail;

/// A hidden banner across the middle of the screen.
fn spawn_banner(mut commands: Commands) {
    commands
        .spawn((
            Banner,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                top: percent(36),
                left: px(0),
                right: px(0),
                padding: UiRect::axes(px(20), px(18)),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: px(6),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
        ))
        .with_children(|b| {
            b.spawn((
                Text::default(),
                TextFont {
                    font_size: FontSize::Px(64.0),
                    ..default()
                },
                TextColor(Color::WHITE),
                BannerTitle,
            ));
            b.spawn((
                Text::default(),
                TextFont {
                    font_size: FontSize::Px(20.0),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.85, 0.85)),
                BannerDetail,
            ));
        });
}

/// The banner's title text and colour.
type BannerTitleText<'a> = (&'a mut Text, &'a mut TextColor);

/// Once the match is over, or the controlled player has lost, shows who
/// won: "Victory" or "Defeat" for a player, the winner's colour for a
/// spectator.
fn update_banner(
    game: Res<Game>,
    control: Res<Control>,
    mut banner: Single<&mut Visibility, With<Banner>>,
    mut title: Single<BannerTitleText, (With<BannerTitle>, Without<BannerDetail>)>,
    mut detail: Single<&mut Text, (With<BannerDetail>, Without<BannerTitle>)>,
) {
    let m = game.sim.match_state();
    let me = control.player;
    let lost = me.and_then(|p| m.defeated_at(p));
    let Some(end) = m.result().map(|r| r.tick).or(lost) else {
        if **banner != Visibility::Hidden {
            **banner = Visibility::Hidden;
        }
        return;
    };
    let winner = m.result().and_then(|r| r.winner);
    let name = |p: u8| {
        let n = player_name(p);
        let mut c = n.chars();
        c.next()
            .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
    };
    let colour = player_colour;
    let (text, tint) = match (me, winner) {
        (Some(p), Some(w)) if p == w => ("Victory".to_owned(), colour(p)),
        (Some(p), _) if lost.is_some() => ("Defeat".to_owned(), colour(p)),
        (_, Some(w)) => (format!("{} wins", name(w)), colour(w)),
        (_, None) => ("Draw".to_owned(), Color::WHITE),
    };
    let secs = end as f32 * sim::TICK_SECONDS;
    let fallen: Vec<String> = (0..game.players as u8)
        .filter(|&p| m.is_defeated(p))
        .map(name)
        .collect();
    let at = format!("{}:{:02}", (secs / 60.0) as u32, secs as u32 % 60);
    let line = match fallen.len() {
        1 => format!("{} commander destroyed at {at}", fallen[0]),
        _ => format!(
            "{} commanders destroyed; the last at {at}",
            fallen.join(", ")
        ),
    };
    let (t, c) = &mut *title;
    if t.0 != text {
        t.0 = text;
        c.0 = tint.mix(&Color::WHITE, 0.35);
    }
    if detail.0 != line {
        detail.0 = line;
    }
    if **banner != Visibility::Inherited {
        **banner = Visibility::Inherited;
    }
}
