//! `--frame-bench N`: renders offscreen as fast as the renderer allows,
//! waits out a warm-up while pipelines compile, then times N frames and
//! prints the mean, 95th-percentile and worst frame time before exiting.
//! The simulation runs through the warm-up, so the scene is busy, and is
//! paused while frames are timed: the numbers are the renderer's alone,
//! and repeat from run to run. With `--frame-bench-live` it keeps
//! running, which shows what ticks on the simulation thread cost frames.
//! The simulation's own cost is measured by
//! `cargo run --release -p sim --example bench`.
//!
//! With `--zoom-bench N` it instead flips the camera across the strategic
//! threshold N times, paused, and prints the slowest frame after each
//! switch, which shows the cost of swapping icons and models. It fails if
//! a pipeline compiles while it measures, since that frame would stall.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::render_resource::{PipelineCache, PipelineDescriptor};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp, RenderSystems};

/// Frames and seconds to wait before measuring.
const WARM_UP_FRAMES: u32 = 120;
const WARM_UP: Duration = Duration::from_secs(4);

pub struct FrameBenchPlugin {
    pub frames: u32,
    /// Keep the simulation running while measuring.
    pub live: bool,
    /// Flip the zoom across the strategic threshold this many times.
    pub zoom: Option<u32>,
}

/// Frames between zoom switches, and camera distances either side of the
/// strategic threshold.
pub const SWITCH_EVERY: usize = 40;
const ZOOM_FAR: f32 = crate::camera::STRATEGIC_DIST * 1.2;
const ZOOM_NEAR: f32 = 450.0;

impl Plugin for FrameBenchPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Bench {
            frames: self.frames,
            live: self.live,
            zoom: self.zoom,
            started: None,
            warm_up_frames: 0,
            last: None,
            first: None,
            times: Vec::with_capacity(self.frames as usize),
        })
        .add_systems(Last, measure);
        if self.zoom.is_some() {
            app.add_systems(PreUpdate, flip_zoom);
        }
        let counter = PipelineCounter::default();
        app.insert_resource(counter.clone());
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .insert_resource(counter)
                .add_systems(Render, count_pipelines.after(RenderSystems::Render));
        }
    }
}

/// Pipelines the render world has created, and whether measuring has
/// started, shared between the worlds.
#[derive(Resource, Clone, Default)]
struct PipelineCounter {
    measuring: Arc<AtomicBool>,
    /// Pipelines added to the cache since measuring started.
    added: Arc<AtomicUsize>,
    seen: Arc<AtomicUsize>,
}

/// Counts pipelines added to the cache once measuring has started, and
/// logs what each is for.
fn count_pipelines(cache: Res<PipelineCache>, counter: Res<PipelineCounter>) {
    let all: Vec<_> = cache.pipelines().collect();
    let seen = counter.seen.swap(all.len(), Ordering::Relaxed);
    if !counter.measuring.load(Ordering::Relaxed) || all.len() <= seen {
        return;
    }
    counter.added.fetch_add(all.len() - seen, Ordering::Relaxed);
    for p in &all[seen..] {
        let (label, shader) = match &p.descriptor {
            PipelineDescriptor::RenderPipelineDescriptor(d) => {
                (d.label.clone(), format!("{:?}", d.vertex.shader.path()))
            }
            PipelineDescriptor::ComputePipelineDescriptor(d) => {
                (d.label.clone(), format!("{:?}", d.shader.path()))
            }
            PipelineDescriptor::MeshPipelineDescriptor(d) => (d.label.clone(), String::new()),
        };
        info!("frame bench: new pipeline {label:?} {shader}");
    }
}

#[derive(Resource)]
struct Bench {
    frames: u32,
    live: bool,
    zoom: Option<u32>,
    started: Option<Instant>,
    warm_up_frames: u32,
    last: Option<Instant>,
    /// When measuring started.
    first: Option<Instant>,
    times: Vec<Duration>,
}

#[allow(clippy::too_many_arguments)]
fn measure(
    mut commands: Commands,
    mut bench: ResMut<Bench>,
    mut virt: ResMut<Time<Virtual>>,
    frame: Res<crate::frame::Frame>,
    batches: Res<crate::instancing::InstanceBatches>,
    target: Res<crate::camera::OffscreenTarget>,
    counter: Res<PipelineCounter>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    let started = *bench.started.get_or_insert(now);
    if bench.last.is_none() {
        bench.warm_up_frames += 1;
        if bench.warm_up_frames == WARM_UP_FRAMES / 2 {
            // The first screenshot compiles a pipeline. Taken here, it
            // leaves the GPU-drained figure at the end to the frames.
            commands.spawn(Screenshot::image(target.0.clone()));
        }
        if bench.warm_up_frames >= WARM_UP_FRAMES && now - started >= WARM_UP {
            bench.last = Some(now);
            bench.first = Some(now);
            if !bench.live {
                virt.pause();
            }
            counter.measuring.store(true, Ordering::Relaxed);
            // Marks the start of measurement in traces and profiles.
            info!("frame bench: measuring");
        }
        return;
    }
    let last = bench.last.replace(now).expect("measuring");
    bench.times.push(now - last);
    if bench.times.len() != bench.frames as usize {
        return;
    }
    let first = bench.first.expect("measuring");
    let added = counter.added.load(Ordering::Relaxed);
    println!("frame bench: {added} pipelines compiled while measuring");
    if bench.zoom.is_some() {
        report_zoom(&bench.times);
        exit.write(if added == 0 {
            AppExit::Success
        } else {
            eprintln!(
                "zoom bench: pipelines compiled on a zoom switch, so something is drawn for \
                 the first time; register it with the warm-up"
            );
            AppExit::error()
        });
        return;
    }
    let mut sorted = bench.times.clone();
    sorted.sort();
    let total: Duration = sorted.iter().sum();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let n = sorted.len();
    let report = format!(
        "frame bench (simulation {}): {n} frames, {} units, {} instances, {} lines, mean {:.2} ms ({:.0} fps), median {:.2} ms, \
         p10 {:.2} ms, p95 {:.2} ms, worst {:.2} ms",
        if bench.live { "running" } else { "paused" },
        frame.units.len(),
        batches.instance_count(),
        batches.line_count(),
        ms(total / n as u32),
        n as f64 / total.as_secs_f64(),
        ms(sorted[n / 2]),
        // The frames that other programs did not hold up.
        ms(sorted[n / 10]),
        ms(sorted[(n * 95 / 100).min(n - 1)]),
        ms(sorted[n - 1]),
    );
    // Reading the last frame back waits for the GPU to finish every frame
    // queued, so the mean including it bounds GPU time too.
    commands.spawn(Screenshot::image(target.0.clone())).observe(
        move |_: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
            let all = first.elapsed();
            println!(
                "{report}; with the GPU drained, mean {:.2} ms",
                all.as_secs_f64() * 1e3 / n as f64
            );
            exit.write(AppExit::Success);
        },
    );
}

/// Once measuring, moves the camera across the strategic threshold every
/// [`SWITCH_EVERY`] frames. Before that it holds the camera on the far
/// side, from the first frame, so no model is drawn during warm-up.
fn flip_zoom(bench: Res<Bench>, mut rts: ResMut<crate::camera::RtsCamera>) {
    if bench.last.is_none() {
        if rts.dist != ZOOM_FAR {
            rts.dist = ZOOM_FAR;
        }
        return;
    }
    let n = bench.times.len();
    if n.is_multiple_of(SWITCH_EVERY) {
        let near = (n / SWITCH_EVERY).is_multiple_of(2);
        rts.dist = if near { ZOOM_NEAR } else { ZOOM_FAR };
    }
}

/// Prints, for each switch, the slowest frame among those that follow it,
/// against the median frame overall.
fn report_zoom(times: &[Duration]) {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let mut sorted = times.to_vec();
    sorted.sort();
    println!(
        "zoom bench: median frame {:.2} ms",
        ms(sorted[sorted.len() / 2])
    );
    for (k, chunk) in times.chunks(SWITCH_EVERY).enumerate() {
        let worst = chunk.iter().take(8).max().copied().unwrap_or_default();
        let at = chunk.iter().take(8).position(|t| *t == worst).unwrap_or(0);
        let total: Duration = chunk.iter().take(8).sum();
        println!(
            "  switch {k:2} {}: worst {:6.2} ms (frame {at}), first 8 frames {:6.2} ms",
            if k % 2 == 0 { "in " } else { "out" },
            ms(worst),
            ms(total),
        );
    }
}
