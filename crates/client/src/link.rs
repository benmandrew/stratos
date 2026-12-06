//! Runs simulation ticks on a worker thread, so that a slow tick does not
//! hold up frames.
//!
//! Between ticks the [`Game`] is a resource like any other. At each fixed
//! step, [`TickWindow::Collect`] waits for the tick in flight, the systems
//! in [`TickWindow::Read`] read the new state (the [`Frame`] snapshot and
//! effects), and [`TickWindow::Due`] marks the next tick as due. At the
//! end of the frame, after every system that uses the game has run,
//! [`Launch`] takes the game out of the world and sends it to the worker
//! for that tick. The worker usually finishes within a frame or two, and
//! the game returns at the start of the next frame after that. A frame
//! with more than one fixed step runs the extra ticks inline.
//!
//! While the game is away, systems in [`UsesGame`] do not run: they keep
//! what they last showed. Anything drawn every frame reads the [`Frame`]
//! instead, and gizmos drawn from the game are held by [`HeldGizmos`]. A
//! frame with input waits for the game, so no click or key is lost.
//!
//! [`Frame`]: crate::frame::Frame

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use bevy::gizmos::config::GizmoConfigGroup;
use bevy::gizmos::gizmos::GizmoStorage;
use bevy::gizmos::{
    GizmoMeshSystems, clear_gizmo_context, collect_requested_gizmos, propagate_gizmos,
};
use bevy::input::mouse::MouseButton;
use bevy::prelude::*;

use crate::Game;

/// Systems that read or write the [`Game`]. They run only while the game
/// is home, not while the worker runs a tick.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct UsesGame;

/// Waiting for the game on a frame with input, in `PreUpdate`.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct InputWait;

/// The steps of each fixed step, in order.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TickWindow {
    /// Wait for the tick in flight.
    Collect,
    /// Read the new state; the game is home.
    Read,
    /// Mark the next tick as due.
    Due,
}

/// Sending the game away for the due tick, in `Last`, after every system
/// in [`UsesGame`].
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Launch;

/// Gizmos drawn from the game. While the game is away, the systems that
/// draw them do not run, and the last lines they drew are shown again.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct HeldGizmos;

/// The storage the held lines are kept in between frames.
struct Held;

pub struct LinkPlugin;

impl Plugin for LinkPlugin {
    fn build(&self, app: &mut App) {
        let (to_worker, jobs) = channel::<Box<Game>>();
        let (done, from_worker) = channel::<Box<Game>>();
        std::thread::Builder::new()
            .name("simulation".into())
            .spawn(move || {
                let pool = rayon::ThreadPoolBuilder::new()
                    .thread_name(|k| format!("simulation {k}"))
                    .build()
                    .expect("the simulation's thread pool starts");
                for mut game in jobs {
                    pool.install(|| game.step());
                    if done.send(game).is_err() {
                        break;
                    }
                }
            })
            .expect("the simulation thread starts");
        let home = resource_exists::<Game>;
        app.insert_resource(Worker {
            to_worker,
            from_worker: Mutex::new(from_worker),
            away: false,
            due: false,
        })
        .configure_sets(PreUpdate, UsesGame.run_if(home))
        .configure_sets(Update, UsesGame.run_if(home))
        .configure_sets(PostUpdate, UsesGame.run_if(home))
        .configure_sets(Last, UsesGame.run_if(home))
        .configure_sets(
            FixedUpdate,
            (TickWindow::Collect, TickWindow::Read, TickWindow::Due).chain(),
        )
        .configure_sets(Last, Launch.after(UsesGame))
        .add_systems(First, poll)
        .add_systems(
            PreUpdate,
            wait_for_input
                .in_set(InputWait)
                .after(bevy::input::InputSystems),
        )
        .add_systems(FixedUpdate, collect.in_set(TickWindow::Collect))
        .add_systems(FixedUpdate, mark_due.in_set(TickWindow::Due))
        .add_systems(Last, launch.in_set(Launch));
    }
}

/// Holds the gizmos drawn from the game while it is away; see
/// [`HeldGizmos`].
pub struct HeldGizmosPlugin;

impl Plugin for HeldGizmosPlugin {
    fn build(&self, app: &mut App) {
        let home = resource_exists::<Game>;
        app.init_gizmo_group::<HeldGizmos>()
            .init_resource::<GizmoStorage<HeldGizmos, Held>>()
            .add_systems(
                Last,
                (
                    (
                        clear_gizmo_context::<HeldGizmos, Held>,
                        collect_requested_gizmos::<HeldGizmos, Held>,
                    )
                        .chain()
                        .run_if(home)
                        .before(Launch),
                    propagate_gizmos::<HeldGizmos, Held>,
                )
                    .chain()
                    .before(GizmoMeshSystems),
            );
    }
}

/// The channels to the simulation thread.
#[derive(Resource)]
struct Worker {
    to_worker: Sender<Box<Game>>,
    /// In a mutex only because a resource must be `Sync`.
    from_worker: Mutex<Receiver<Box<Game>>>,
    /// Whether the game is on the worker.
    away: bool,
    /// Whether a fixed step has passed whose tick has not yet run.
    due: bool,
}

impl Worker {
    /// Waits for the game to come back, if it is away.
    fn wait(&mut self, world: &mut World) {
        if self.away {
            let game = self
                .from_worker
                .get_mut()
                .expect("the channel's lock is not poisoned")
                .recv()
                .expect("the simulation thread is alive");
            world.insert_resource(*game);
            self.away = false;
        }
    }
}

/// Brings the game home in the world, waiting for the worker if it is
/// running a tick.
pub fn bring_home(world: &mut World) {
    world.resource_scope(|world, mut worker: Mut<Worker>| worker.wait(world));
}

/// Takes the game back if the worker has finished.
fn poll(world: &mut World) {
    world.resource_scope(|world, mut worker: Mut<Worker>| {
        if worker.away
            && let Ok(game) = worker
                .from_worker
                .get_mut()
                .expect("the channel's lock is not poisoned")
                .try_recv()
        {
            world.insert_resource(*game);
            worker.away = false;
        }
    });
}

/// On a frame with input, waits for the game, so that the systems that
/// handle input can run.
fn wait_for_input(world: &mut World) {
    let mouse = world.resource::<ButtonInput<MouseButton>>();
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let input = mouse.get_just_pressed().next().is_some()
        || mouse.get_just_released().next().is_some()
        || keys.get_just_pressed().next().is_some();
    if input {
        bring_home(world);
    }
}

/// Waits for the tick in flight, or runs the due tick here if this frame
/// has had a fixed step already and the tick is still waiting to be sent.
fn collect(world: &mut World) {
    bring_home(world);
    if std::mem::take(&mut world.resource_mut::<Worker>().due)
        && let Some(mut game) = world.get_resource_mut::<Game>()
    {
        game.step();
    }
}

/// Marks the next tick as due, to run at the end of the frame.
fn mark_due(mut worker: ResMut<Worker>) {
    worker.due = true;
}

/// Sends the game to the worker for the due tick.
fn launch(world: &mut World) {
    if !world.resource::<Worker>().due {
        return;
    }
    let Some(game) = world.remove_resource::<Game>() else {
        return;
    };
    let mut worker = world.resource_mut::<Worker>();
    worker
        .to_worker
        .send(Box::new(game))
        .expect("the simulation thread is alive");
    worker.away = true;
    worker.due = false;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;

    use super::*;

    /// Frames on which a system in [`UsesGame`] ran in `Update`, and fixed
    /// steps.
    #[derive(Resource, Default)]
    struct Counts {
        update: u32,
        fixed: u32,
    }

    fn count_update(mut counts: ResMut<Counts>, _game: Res<Game>) {
        counts.update += 1;
    }

    fn count_fixed(mut counts: ResMut<Counts>) {
        counts.fixed += 1;
    }

    /// An app with the demo game, advancing its clock by `frame` each
    /// update, with a 10 Hz fixed step.
    fn app(frame: Duration) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, LinkPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(frame))
            .insert_resource(Time::<Fixed>::from_hz(10.0))
            .insert_resource(Game::demo())
            .init_resource::<Counts>()
            .add_systems(Update, count_update.in_set(UsesGame))
            .add_systems(FixedUpdate, count_fixed.in_set(TickWindow::Read));
        app
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn game_systems_run_on_frames_with_a_tick() {
        // One fixed step on every frame: the game must still be home for
        // `Update`, or input on those frames is lost.
        let mut app = app(Duration::from_millis(100));
        let start = app.world().resource::<Game>().sim.current_tick();
        for _ in 0..20 {
            app.update();
        }
        let counts = app.world().resource::<Counts>();
        assert!(counts.fixed >= 19, "{} fixed steps", counts.fixed);
        assert_eq!(counts.update, 20);
        let fixed = counts.fixed;
        bring_home(app.world_mut());
        let ticks = app.world().resource::<Game>().sim.current_tick() - start;
        assert_eq!(ticks, fixed, "one tick per fixed step");
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "needs a release build")]
    fn several_fixed_steps_in_a_frame_run_every_tick() {
        // Two fixed steps a frame, as at high game speed. (Bevy caps a
        // frame's virtual time at 250 ms.)
        let mut app = app(Duration::from_millis(200));
        let start = app.world().resource::<Game>().sim.current_tick();
        for _ in 0..10 {
            app.update();
        }
        let counts = app.world().resource::<Counts>();
        assert!(counts.fixed >= 18, "{} fixed steps", counts.fixed);
        assert_eq!(counts.update, 10);
        let fixed = counts.fixed;
        bring_home(app.world_mut());
        let ticks = app.world().resource::<Game>().sim.current_tick() - start;
        assert_eq!(ticks, fixed, "one tick per fixed step");
    }
}
