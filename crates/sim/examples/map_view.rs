//! Draws generated skirmish maps and checks them.
//!
//! `cargo run --release -p sim --example map_view -- [--seeds LO-HI] [--km K]
//! [--players N] [--out DIR]` prints each map's share of steep ground and
//! whether the widest units can walk between the starts, and with `--out`
//! writes a shaded PPM picture of each: steep ground red, starts white,
//! deposits yellow.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use sim::nav::MAX_CLEARANCE;
use sim::{NavGrid, generate_skirmish_map};

fn main() {
    let (mut seeds, mut km, mut players, mut out) = (1..=6u64, 10u32, 2usize, None::<PathBuf>);
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().expect("a value");
        match k.as_str() {
            "--seeds" => {
                let (lo, hi) = v.split_once('-').unwrap_or((&v, &v));
                seeds = lo.parse().expect("a seed")..=hi.parse().expect("a seed");
            }
            "--km" => km = v.parse().expect("a size"),
            "--players" => players = v.parse().expect("a count"),
            "--out" => out = Some(v.into()),
            _ => panic!("unknown argument {k}"),
        }
    }
    for seed in seeds {
        let t = std::time::Instant::now();
        let (map, info) = generate_skirmish_map(seed, km * 100 + 1, players);
        let wall = t.elapsed();
        let nav = NavGrid::new(&map);
        let cells = nav.cols() * nav.rows();
        let blocked = (0..cells).filter(|&c| nav.is_blocked(c)).count();
        let component = |p| nav.component(nav.cell_at(p), MAX_CLEARANCE);
        let home = component(info.starts[0]);
        let cut = (info.starts.iter().chain(&info.deposits))
            .filter(|&&p| home.is_none() || component(p) != home)
            .count();
        let open = (0..cells).filter(|&c| nav.passable(c, 1)).count();
        let joined = (0..cells)
            .filter(|&c| {
                nav.passable(c, 1)
                    && nav.component(c, 1) == nav.component(nav.cell_at(info.starts[0]), 1)
            })
            .count();
        let (lo, hi) = (map.heights().iter().min(), map.heights().iter().max());
        println!(
            "seed {seed}: {:.1}% steep, {cut} starts or deposits cut off, {:.2}% of open ground \
             cut off, heights {} to {} m, in {wall:.0?}",
            100.0 * blocked as f32 / cells as f32,
            100.0 * (open - joined) as f32 / open as f32,
            lo.unwrap() / 64,
            hi.unwrap() / 64,
        );
        let Some(dir) = &out else { continue };
        let step = (nav.cols() / 700).max(1);
        let n = nav.cols() / step;
        let mut img = format!("P6 {n} {n} 255\n").into_bytes();
        for r in (0..n).rev() {
            for c in 0..n {
                let (x, y) = (c * step, r * step);
                let p = sim::Vec2::new(x as f32, y as f32) * 10.0;
                let near = |v: &[sim::Vec2], m: f32| v.iter().any(|&q| (q - p).length() < m);
                let h = |x: u32, y: u32| f32::from(map.raw(x, y)) / 64.0;
                let slope = (h(x + 1, y) - h(x, y) - h(x, y + 1) + h(x, y)) / 10.0;
                let light = (0.62 + 0.9 * slope + h(x, y) / 900.0).clamp(0.05, 1.0);
                let rgb = if near(&info.starts, 90.0) {
                    [255, 255, 255]
                } else if near(&info.deposits, 40.0) {
                    [250, 210, 40]
                } else if nav.is_blocked(y * nav.cols() + x) {
                    [(230.0 * light) as u8, 60, 50]
                } else {
                    [
                        (130.0 * light) as u8,
                        (190.0 * light) as u8,
                        (110.0 * light) as u8,
                    ]
                };
                img.extend(rgb);
            }
        }
        std::fs::create_dir_all(dir).expect("the directory");
        std::fs::write(dir.join(format!("map-{players}p-{km}km-{seed}.ppm")), img)
            .expect("written");
    }
}
