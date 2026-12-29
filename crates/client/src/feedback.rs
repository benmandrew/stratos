//! Feedback for the player: notices when a structure finishes, a unit is
//! ready or an upgrade is done, and alerts when the commander, the base
//! or an extractor is under attack.
//!
//! The simulation reports none of these, so after each tick the client
//! compares the player's own entities with what it saw after the last:
//! a structure that is now complete has finished, one whose type changed
//! has upgraded, a unit ID above the highest seen is a new unit, and a
//! drop in health is a hit. The commander's health comes from the
//! [`Frame`] snapshot, the structures' from the game. The player is the
//! one the viewer controls, or else the viewpoint's; the all-seeing
//! spectator gets neither notices nor alerts.
//!
//! Alerts of one kind come at most once per [`ALERT_COOLDOWN_TICKS`].
//! Notices and alerts go to the status line through `game.notice`; an
//! alert there is not replaced by a lesser notice for a few seconds.
//!
//! Other modules read what happens as Bevy messages: [`OrderEvent`] for
//! each order the viewer gives, [`NoticeEvent`] and [`AlertEvent`]. The
//! order markers read them, and so can sound.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use sim::{CommandKind, StructureKind, StructureTypeId, UnitTypeId, WaypointKind};

use crate::Game;
use crate::frame::Frame;
use crate::intel::Viewpoint;
use crate::ui::Control;

/// Game ticks between two alerts of one kind: 8 s.
pub const ALERT_COOLDOWN_TICKS: u32 = 80;
/// A drop in health smaller than this is not a hit.
const HIT_EPSILON: f32 = 0.5;
/// How long an alert or someone else's notice holds the status line
/// against lesser notices.
const HOLD: Duration = Duration::from_secs(3);

pub struct FeedbackPlugin;

impl Plugin for FeedbackPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OrderEvent>()
            .add_message::<NoticeEvent>()
            .add_message::<AlertEvent>()
            .init_resource::<Watch>()
            .init_resource::<LastAlert>()
            .add_systems(
                FixedUpdate,
                watch
                    .in_set(crate::link::TickWindow::Read)
                    .after(crate::frame::Snapshot),
            );
    }
}

/// What kind of order the viewer gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OrderKind {
    Move,
    AttackMove,
    Attack,
    /// Units sent to patrol between points.
    Patrol,
    /// Units told to guard a unit or structure of their own side.
    Guard,
    /// Engineers sent to build a structure.
    Build,
    /// Engineers sent to repair, or to help build.
    Repair,
    /// Engineers sent to reclaim: one wreck, an area or a patrol.
    Reclaim,
    /// A factory rally point.
    Rally,
    /// Land units sent to board a transport.
    Load,
    /// Transports sent to set their passengers down.
    Unload,
    /// A ferry route, or units sent to one.
    Ferry,
    /// Units told to drop their orders.
    Stop,
    /// A structure's site, upgrade or current unit cancelled.
    Cancel,
}

impl OrderKind {
    /// The kind of a command the viewer sends, if it is an order.
    pub fn of(kind: &CommandKind) -> Option<Self> {
        Some(match kind {
            CommandKind::Move { .. } => Self::Move,
            CommandKind::AttackMove { .. } => Self::AttackMove,
            CommandKind::Attack { .. } | CommandKind::AttackBlip { .. } => Self::Attack,
            CommandKind::Waypoint { kind, .. } | CommandKind::March { kind, .. } => match kind {
                WaypointKind::Move => Self::Move,
                WaypointKind::AttackMove => Self::AttackMove,
                WaypointKind::Patrol => Self::Patrol,
            },
            CommandKind::Guard { .. } => Self::Guard,
            CommandKind::Build { .. } => Self::Build,
            CommandKind::Repair { .. } => Self::Repair,
            CommandKind::Reclaim { .. }
            | CommandKind::AreaReclaim { .. }
            | CommandKind::PatrolReclaim { .. } => Self::Reclaim,
            CommandKind::SetRally { .. } => Self::Rally,
            CommandKind::Load { .. } => Self::Load,
            CommandKind::Unload { .. } => Self::Unload,
            CommandKind::Ferry { .. } | CommandKind::SendToFerry { .. } => Self::Ferry,
            CommandKind::Stop { .. } => Self::Stop,
            CommandKind::Cancel { .. } => Self::Cancel,
            _ => return None,
        })
    }
}

/// An order the viewer gave: one message per kind of order in a click,
/// at the point it was given, so it can be marked and acknowledged.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct OrderEvent {
    pub player: u8,
    pub kind: OrderKind,
    /// The ground point of the order: the target's position for an
    /// attack, the selection's centre for a stop or cancel.
    pub at: sim::Vec2,
    /// Units or structures given the order.
    pub count: usize,
}

impl OrderEvent {
    /// The message for a command the viewer sends at `at`, if it is an
    /// order.
    pub fn for_command(player: u8, kind: &CommandKind, at: sim::Vec2) -> Option<Self> {
        let count = match kind {
            CommandKind::Move { units, .. }
            | CommandKind::AttackMove { units, .. }
            | CommandKind::Waypoint { units, .. }
            | CommandKind::March { units, .. }
            | CommandKind::Guard { units, .. }
            | CommandKind::Attack { units, .. }
            | CommandKind::AttackBlip { units, .. }
            | CommandKind::Stop { units }
            | CommandKind::Build { units, .. }
            | CommandKind::Repair { units, .. }
            | CommandKind::Reclaim { units, .. }
            | CommandKind::AreaReclaim { units, .. }
            | CommandKind::PatrolReclaim { units, .. }
            | CommandKind::Load { units, .. }
            | CommandKind::SendToFerry { units, .. } => units.len(),
            CommandKind::Unload { transports, .. } | CommandKind::Ferry { transports, .. } => {
                transports.len()
            }
            CommandKind::SetRally { structures, .. } | CommandKind::Cancel { structures } => {
                structures.len()
            }
            _ => 0,
        };
        Some(Self {
            player,
            kind: OrderKind::of(kind)?,
            at,
            count,
        })
    }
}

/// Something of the player's that is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    StructureFinished(StructureTypeId),
    /// A unit is out of its factory.
    UnitReady(UnitTypeId),
    /// A structure has upgraded into this type.
    UpgradeDone(StructureTypeId),
}

#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct NoticeEvent {
    pub player: u8,
    pub kind: NoticeKind,
    pub at: sim::Vec2,
}

/// What is under attack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    Commander,
    /// Any structure but an extractor.
    Base,
    Extractor,
}

impl AlertKind {
    const ALL: [Self; 3] = [Self::Commander, Self::Base, Self::Extractor];

    fn index(self) -> usize {
        match self {
            Self::Commander => 0,
            Self::Base => 1,
            Self::Extractor => 2,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Commander => "Commander under attack",
            Self::Base => "Base under attack",
            Self::Extractor => "Extractor under attack",
        }
    }
}

#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct AlertEvent {
    pub player: u8,
    pub kind: AlertKind,
    /// Where the hardest-hit entity of that kind stands.
    pub at: sim::Vec2,
}

/// The latest alert, for the key that moves the camera to it.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct LastAlert(pub Option<(AlertKind, sim::Vec2)>);

/// Lets an alert of each kind through at most once per
/// [`ALERT_COOLDOWN_TICKS`].
#[derive(Clone, Copy, Debug, Default)]
pub struct AlertLimiter {
    last: [Option<u32>; 3],
}

impl AlertLimiter {
    /// Whether an alert of `kind` may go out at `tick`; if so, it is
    /// counted as sent.
    pub fn allow(&mut self, kind: AlertKind, tick: u32) -> bool {
        let last = &mut self.last[kind.index()];
        if last.is_some_and(|t| tick < t.saturating_add(ALERT_COOLDOWN_TICKS) && tick >= t) {
            return false;
        }
        *last = Some(tick);
        true
    }
}

/// One of the player's structures as seen after a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeenStructure {
    pub id: u64,
    pub stype: StructureTypeId,
    pub complete: bool,
    pub health: f32,
    pub at: sim::Vec2,
}

/// One of the player's units as seen after a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeenUnit {
    pub id: u64,
    pub utype: UnitTypeId,
    pub health: f32,
    pub at: sim::Vec2,
}

/// What one player had after the last tick seen.
#[derive(Default)]
pub struct Tracker {
    structures: BTreeMap<u64, SeenStructure>,
    /// The highest unit ID seen; IDs only grow.
    last_unit: Option<u64>,
    /// Commanders' health, by ID.
    commanders: Vec<(u64, f32)>,
    limiter: AlertLimiter,
}

impl Tracker {
    /// Compares the player's entities after `tick` with the last ones
    /// seen, and returns what finished and what is under attack, alerts
    /// already rate limited. The first call only takes note.
    pub fn update(
        &mut self,
        tick: u32,
        structures: &[SeenStructure],
        units: &[SeenUnit],
    ) -> (Vec<NoticeKindAt>, Vec<(AlertKind, sim::Vec2)>) {
        let first = self.last_unit.is_none();
        let mut notices = Vec::new();
        // The largest hit of each kind this tick, and where.
        let mut hits: [Option<(f32, sim::Vec2)>; 3] = [None; 3];
        let mut hit = |kind: AlertKind, loss: f32, at: sim::Vec2| {
            let h = &mut hits[kind.index()];
            if loss > HIT_EPSILON && h.is_none_or(|(l, _)| loss > l) {
                *h = Some((loss, at));
            }
        };
        for s in structures {
            let Some(before) = self.structures.get(&s.id) else {
                continue;
            };
            if before.stype != s.stype {
                notices.push((NoticeKind::UpgradeDone(s.stype), s.at));
                continue;
            }
            // A finished tier 4 site gives way to its unit, which has a
            // notice of its own.
            if !before.complete && s.complete && s.stype.def().assembles.is_none() {
                notices.push((NoticeKind::StructureFinished(s.stype), s.at));
            }
            let kind = if s.stype.def().kind == StructureKind::MassExtractor {
                AlertKind::Extractor
            } else {
                AlertKind::Base
            };
            hit(kind, before.health - s.health, s.at);
        }
        self.structures.clear();
        self.structures
            .extend(structures.iter().map(|s| (s.id, *s)));

        let last = self.last_unit.unwrap_or(0);
        let mut commanders = Vec::new();
        for u in units {
            if u.utype.is_commander() {
                if let Some(&(_, h)) = self.commanders.iter().find(|c| c.0 == u.id) {
                    hit(AlertKind::Commander, h - u.health, u.at);
                }
                commanders.push((u.id, u.health));
            } else if !first && u.id > last {
                notices.push((NoticeKind::UnitReady(u.utype), u.at));
            }
        }
        self.commanders = commanders;
        let top = units.iter().map(|u| u.id).max().unwrap_or(0);
        self.last_unit = Some(last.max(top));

        let mut alerts = Vec::new();
        for kind in AlertKind::ALL {
            if let Some((_, at)) = hits[kind.index()]
                && !first
                && self.limiter.allow(kind, tick)
            {
                alerts.push((kind, at));
            }
        }
        if first {
            notices.clear();
        }
        (notices, alerts)
    }
}

/// A notice with where it happened.
pub type NoticeKindAt = (NoticeKind, sim::Vec2);

/// The feedback state between ticks.
#[derive(Resource, Default)]
struct Watch {
    /// The player watched and the frame's reset count, when last synced.
    synced: Option<(u8, u32)>,
    tracker: Tracker,
    /// When this module last set `game.notice`, and the notice's rank.
    shown: Option<(Instant, u8)>,
}

/// A name with its first letter in capitals.
fn capitalised(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The status line's text for a tick's notices and alerts, with its rank:
/// 2 for an alert, 1 for a finished structure or upgrade, 0 for units.
pub fn notice_text(
    notices: &[NoticeKindAt],
    alerts: &[(AlertKind, sim::Vec2)],
) -> Option<(String, u8)> {
    if let Some((kind, _)) = alerts.first() {
        let mut s = kind.text().to_owned();
        for (k, _) in &alerts[1..] {
            s.push_str(", ");
            s.push_str(&k.text().to_lowercase());
        }
        s.push_str(" (J to look)");
        return Some((s, 2));
    }
    let done: Vec<String> = notices
        .iter()
        .filter_map(|(n, _)| match n {
            NoticeKind::StructureFinished(t) => {
                Some(format!("{} finished", capitalised(t.def().name)))
            }
            NoticeKind::UpgradeDone(t) => Some(format!("Upgraded to {}", t.def().name)),
            NoticeKind::UnitReady(_) => None,
        })
        .collect();
    if let Some(first) = done.first() {
        let more = done.len() - 1;
        return Some(if more > 0 {
            (format!("{first}, and {more} more"), 1)
        } else {
            (first.clone(), 1)
        });
    }
    let units: Vec<UnitTypeId> = notices
        .iter()
        .filter_map(|(n, _)| match n {
            NoticeKind::UnitReady(t) => Some(*t),
            _ => None,
        })
        .collect();
    match units.as_slice() {
        [] => None,
        [t] => Some((format!("{} ready", capitalised(t.def().name)), 0)),
        _ => Some((format!("{} units ready", units.len()), 0)),
    }
}

/// Whether a notice of `rank` may replace the status line's notice, set
/// at `current`. Alerts always may; a lesser notice waits while an alert,
/// or a notice from elsewhere such as a save, is fresh.
fn may_replace(
    current: Option<Instant>,
    mine: Option<(Instant, u8)>,
    rank: u8,
    now: Instant,
) -> bool {
    let Some(at) = current else {
        return true;
    };
    if rank >= 2 || now.saturating_duration_since(at) >= HOLD {
        return true;
    }
    match mine {
        Some((t, r)) if t == at => rank >= r,
        _ => false,
    }
}

/// After each tick, compares the player's entities with the last tick
/// seen, and sends notices and alerts.
#[allow(clippy::too_many_arguments)]
fn watch(
    mut game: ResMut<Game>,
    frame: Res<Frame>,
    control: Res<Control>,
    viewpoint: Res<Viewpoint>,
    mut state: ResMut<Watch>,
    mut last_alert: ResMut<LastAlert>,
    mut notices_out: MessageWriter<NoticeEvent>,
    mut alerts_out: MessageWriter<AlertEvent>,
) {
    let Some(me) = control.player.or(viewpoint.0) else {
        state.synced = None;
        return;
    };
    if state.synced != Some((me, frame.resets)) {
        state.synced = Some((me, frame.resets));
        state.tracker = Tracker::default();
        last_alert.0 = None;
    }
    let s = game.sim.structures();
    let structures: Vec<SeenStructure> = (0..s.len())
        .filter(|&j| s.owners()[j] == me && s.types()[j].def().kind != StructureKind::Block)
        .map(|j| SeenStructure {
            id: s.ids()[j].0,
            stype: s.types()[j],
            complete: s.is_complete(j),
            health: s.health()[j],
            at: s.footprints()[j].centre(),
        })
        .collect();
    let u = &frame.units;
    let units: Vec<SeenUnit> = (0..u.len())
        .filter(|&i| u.owners[i] == me)
        .map(|i| SeenUnit {
            id: u.ids[i],
            utype: u.types[i],
            health: u.health[i],
            at: crate::to_ground(u.cur[i]),
        })
        .collect();
    let tick = frame.tick.unwrap_or(0);
    let (notices, alerts) = state.tracker.update(tick, &structures, &units);
    for &(kind, at) in &notices {
        notices_out.write(NoticeEvent {
            player: me,
            kind,
            at,
        });
    }
    for &(kind, at) in &alerts {
        alerts_out.write(AlertEvent {
            player: me,
            kind,
            at,
        });
        last_alert.0 = Some((kind, at));
    }
    if let Some((text, rank)) = notice_text(&notices, &alerts) {
        let now = Instant::now();
        let current = game.notice.as_ref().map(|n| n.1);
        if may_replace(current, state.shown, rank, now) {
            game.notice = Some((text, now));
            state.shown = Some((now, rank));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTRACTOR: StructureTypeId = StructureTypeId::MASS_EXTRACTOR_T1;

    fn structure(id: u64, stype: StructureTypeId, complete: bool, health: f32) -> SeenStructure {
        SeenStructure {
            id,
            stype,
            complete,
            health,
            at: sim::Vec2::new(id as f32, 0.0),
        }
    }

    fn unit(id: u64, utype: UnitTypeId, health: f32) -> SeenUnit {
        SeenUnit {
            id,
            utype,
            health,
            at: sim::Vec2::new(0.0, id as f32),
        }
    }

    fn factory() -> StructureTypeId {
        StructureTypeId::buildable()
            .find(|t| t.def().kind == StructureKind::LandFactory)
            .expect("a land factory")
    }

    #[test]
    fn the_first_look_only_takes_note() {
        let mut t = Tracker::default();
        let (n, a) = t.update(
            0,
            &[structure(1, factory(), true, 100.0)],
            &[
                unit(5, UnitTypeId::COMMANDER, 1000.0),
                unit(6, UnitTypeId::LIGHT_TANK, 50.0),
            ],
        );
        assert!(n.is_empty() && a.is_empty());
    }

    /// A tier 4 site gives way to its unit, so only the unit is news.
    #[test]
    fn a_finished_tier_4_site_is_not_news() {
        const SITE: StructureTypeId = StructureTypeId::SIEGE_WALKER_SITE;
        let mut t = Tracker::default();
        let commander = unit(5, UnitTypeId::COMMANDER, 1000.0);
        t.update(0, &[structure(1, SITE, false, 10.0)], &[commander]);
        let (n, a) = t.update(1, &[structure(1, SITE, true, 20_000.0)], &[commander]);
        assert!(n.is_empty() && a.is_empty());
        let walker = unit(7, UnitTypeId::SIEGE_WALKER, 1.0);
        let (n, a) = t.update(2, &[], &[commander, walker]);
        assert_eq!(n[0].0, NoticeKind::UnitReady(UnitTypeId::SIEGE_WALKER));
        assert!(n.len() == 1 && a.is_empty());
    }

    #[test]
    fn finished_structures_upgrades_and_new_units_are_noticed() {
        let mut t = Tracker::default();
        let commander = unit(5, UnitTypeId::COMMANDER, 1000.0);
        t.update(
            0,
            &[
                structure(1, factory(), false, 10.0),
                structure(2, EXTRACTOR, true, 100.0),
            ],
            &[commander, unit(6, UnitTypeId::LIGHT_TANK, 50.0)],
        );
        let upgraded = EXTRACTOR.def().upgrade_to.expect("extractors upgrade");
        let (n, a) = t.update(
            1,
            &[
                structure(1, factory(), true, 400.0),
                structure(2, upgraded, true, 100.0),
                // A new site is not news.
                structure(3, factory(), false, 1.0),
            ],
            &[
                commander,
                unit(6, UnitTypeId::LIGHT_TANK, 50.0),
                unit(9, UnitTypeId::ENGINEER_T1, 50.0),
            ],
        );
        assert!(a.is_empty(), "nothing was hit: {a:?}");
        let kinds: Vec<NoticeKind> = n.iter().map(|n| n.0).collect();
        assert_eq!(
            kinds,
            [
                NoticeKind::StructureFinished(factory()),
                NoticeKind::UpgradeDone(upgraded),
                NoticeKind::UnitReady(UnitTypeId::ENGINEER_T1),
            ]
        );
        // Nothing changes: nothing to tell.
        let (n, _) = t.update(
            2,
            &[
                structure(1, factory(), true, 400.0),
                structure(2, upgraded, true, 100.0),
                structure(3, factory(), false, 1.0),
            ],
            &[commander, unit(9, UnitTypeId::ENGINEER_T1, 50.0)],
        );
        assert!(n.is_empty(), "{n:?}");
    }

    #[test]
    fn hits_raise_one_alert_per_kind_at_the_hardest_hit() {
        let mut t = Tracker::default();
        let before = [
            structure(1, factory(), true, 400.0),
            structure(2, factory(), true, 400.0),
            structure(3, EXTRACTOR, true, 100.0),
        ];
        t.update(0, &before, &[unit(5, UnitTypeId::COMMANDER, 1000.0)]);
        let after = [
            structure(1, factory(), true, 390.0),
            structure(2, factory(), true, 300.0),
            structure(3, EXTRACTOR, true, 100.0),
        ];
        let (_, a) = t.update(1, &after, &[unit(5, UnitTypeId::COMMANDER, 990.0)]);
        assert_eq!(
            a,
            [
                (AlertKind::Commander, sim::Vec2::new(0.0, 5.0)),
                (AlertKind::Base, sim::Vec2::new(2.0, 0.0)),
            ]
        );
        // Repairs and building raise health; that is no hit.
        let healed = [
            structure(1, factory(), true, 400.0),
            structure(2, factory(), true, 400.0),
            structure(3, EXTRACTOR, true, 100.0),
        ];
        let (_, a) = t.update(200, &healed, &[unit(5, UnitTypeId::COMMANDER, 1000.0)]);
        assert!(a.is_empty());
        let (_, a) = t.update(
            201,
            &[healed[0], healed[1], structure(3, EXTRACTOR, true, 60.0)],
            &[unit(5, UnitTypeId::COMMANDER, 1000.0)],
        );
        assert_eq!(a, [(AlertKind::Extractor, sim::Vec2::new(3.0, 0.0))]);
    }

    #[test]
    fn alerts_of_a_kind_wait_out_the_cooldown() {
        let mut l = AlertLimiter::default();
        assert!(l.allow(AlertKind::Base, 100));
        assert!(!l.allow(AlertKind::Base, 101));
        assert!(l.allow(AlertKind::Commander, 101), "kinds are separate");
        assert!(!l.allow(AlertKind::Base, 100 + ALERT_COOLDOWN_TICKS - 1));
        assert!(l.allow(AlertKind::Base, 100 + ALERT_COOLDOWN_TICKS));
        assert!(!l.allow(AlertKind::Base, 100 + ALERT_COOLDOWN_TICKS + 1));
        // A load can take the clock back; an earlier tick is allowed.
        assert!(l.allow(AlertKind::Base, 10));
    }

    #[test]
    fn a_steady_hit_alerts_once_per_cooldown() {
        let mut t = Tracker::default();
        let mut health = 1_000.0;
        t.update(0, &[], &[unit(5, UnitTypeId::COMMANDER, health)]);
        let mut alerts = 0;
        for tick in 1..=(ALERT_COOLDOWN_TICKS * 3) {
            health -= 1.0;
            let (_, a) = t.update(tick, &[], &[unit(5, UnitTypeId::COMMANDER, health)]);
            alerts += a.len();
        }
        assert_eq!(alerts, 3);
    }

    #[test]
    fn the_status_line_says_the_most_urgent_thing() {
        let at = sim::Vec2::new(0.0, 0.0);
        let tank = (NoticeKind::UnitReady(UnitTypeId::LIGHT_TANK), at);
        let done = (NoticeKind::StructureFinished(factory()), at);
        assert_eq!(notice_text(&[], &[]), None);
        let (s, rank) = notice_text(&[tank], &[]).unwrap();
        assert_eq!(rank, 0);
        assert!(
            s.ends_with(" ready") && s.starts_with(|c: char| c.is_uppercase()),
            "{s}"
        );
        assert_eq!(notice_text(&[tank, tank], &[]).unwrap().0, "2 units ready");
        assert_eq!(notice_text(&[tank, done], &[]).unwrap().1, 1);
        let (s, rank) = notice_text(&[tank, done], &[(AlertKind::Base, at)]).unwrap();
        assert_eq!((s.as_str(), rank), ("Base under attack (J to look)", 2));
    }

    #[test]
    fn lesser_notices_wait_for_an_alert_to_be_read() {
        let t0 = Instant::now();
        let soon = t0 + Duration::from_millis(500);
        let later = t0 + HOLD;
        assert!(may_replace(None, None, 0, t0));
        // An alert of ours holds against units ready, but not against
        // another alert.
        assert!(!may_replace(Some(t0), Some((t0, 2)), 0, soon));
        assert!(may_replace(Some(t0), Some((t0, 2)), 2, soon));
        assert!(may_replace(Some(t0), Some((t0, 2)), 0, later));
        // Units ready replace units ready.
        assert!(may_replace(Some(t0), Some((t0, 0)), 0, soon));
        // A save's notice holds against everything but an alert.
        assert!(!may_replace(Some(t0), None, 1, soon));
        assert!(may_replace(Some(t0), None, 2, soon));
    }
}
