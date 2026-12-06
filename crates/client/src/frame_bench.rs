//! `--frame-bench N`: renders offscreen as fast as the renderer allows,
//! waits out a warm-up while pipelines compile, then times N frames and
//! prints the mean, 95th-percentile and worst frame time before exiting.
//! The simulation runs through the warm-up, so the scene is busy, and is
//! paused while frames are timed: the numbers are the renderer's alone,
//! and repeat from run to run. With `--frame-bench-live` it keeps
//! running, which shows what ticks on the simulation thread cost frames.
//! The simulation's own cost is measured by
//! `cargo run --release -p sim --example bench`.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};

/// Frames and seconds to wait before measuring.
const WARM_UP_FRAMES: u32 = 120;
const WARM_UP: Duration = Duration::from_secs(4);

pub struct FrameBenchPlugin {
    pub frames: u32,
    /// Keep the simulation running while measuring.
    pub live: bool,
}

impl Plugin for FrameBenchPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Bench {
            frames: self.frames,
            live: self.live,
            started: None,
            warm_up_frames: 0,
            last: None,
            first: None,
            times: Vec::with_capacity(self.frames as usize),
        })
        .add_systems(Last, measure);
    }
}

#[derive(Resource)]
struct Bench {
    frames: u32,
    live: bool,
    started: Option<Instant>,
    warm_up_frames: u32,
    last: Option<Instant>,
    /// When measuring started.
    first: Option<Instant>,
    times: Vec<Duration>,
}

fn measure(
    mut commands: Commands,
    mut bench: ResMut<Bench>,
    mut virt: ResMut<Time<Virtual>>,
    frame: Res<crate::frame::Frame>,
    batches: Res<crate::instancing::InstanceBatches>,
    target: Res<crate::camera::OffscreenTarget>,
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
    let mut sorted = bench.times.clone();
    sorted.sort();
    let total: Duration = sorted.iter().sum();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let n = sorted.len();
    let report = format!(
        "frame bench (simulation {}): {n} frames, {} units, {} instances, mean {:.2} ms ({:.0} fps), median {:.2} ms, \
         p95 {:.2} ms, worst {:.2} ms",
        if bench.live { "running" } else { "paused" },
        frame.units.len(),
        batches.instance_count(),
        ms(total / n as u32),
        n as f64 / total.as_secs_f64(),
        ms(sorted[n / 2]),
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
