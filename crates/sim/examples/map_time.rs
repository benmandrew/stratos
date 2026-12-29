//! Best of 3 times to generate skirmish maps:
//! `cargo run --release -p sim --example map_time`.

use std::time::Instant;

fn main() {
    for (samples, players) in [(4_001, 2), (4_001, 3), (4_001, 8), (2_001, 2), (2_001, 8)] {
        let best = (0..3)
            .map(|_| {
                let t = Instant::now();
                std::hint::black_box(sim::generate_skirmish_map(1, samples, players));
                t.elapsed().as_secs_f32() * 1e3
            })
            .fold(f32::INFINITY, f32::min);
        println!(
            "{} km, {players} players: {best:.0} ms",
            (samples - 1) / 100
        );
    }
}
