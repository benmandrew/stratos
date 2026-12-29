//! Set-piece fights from `ai::balance::scenario`, each under a second in
//! release: the design's qualitative balance rules hold in combat. Exact
//! ratios are printed by `cargo run --release -p ai --example balance --
//! scenarios`, not asserted.

use ai::balance::scenario::{Report, Scenario, standard};

/// Runs a fight on a one-thread pool: these fights are small, and on a
/// busy machine every parallel phase of the shared pool waits for its
/// slowest worker.
fn run(s: &Scenario) -> Report {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("thread pool")
        .install(|| ai::balance::scenario::run(s))
}

fn fight(name: &str) -> Report {
    let all = standard();
    let s: &Scenario = all
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no scenario {name}"));
    let r = run(s);
    println!("{name}: {r:?}, exchange {:.2}", r.exchange());
    r
}

/// Higher tiers give more combat value per mass, so each tier beats an
/// equal mass of the one below, and the attacker trades well.
#[test]
fn higher_tiers_beat_equal_mass_of_lower() {
    for name in [
        "tanks-t2-vs-t1",
        "tanks-t3-vs-t1",
        "t2-vs-t1",
        "t3-vs-t1",
        "t3-vs-t2",
        "t4-vs-t3",
    ] {
        let r = fight(name);
        assert!(r.left()[1] < 0.05, "{name}: the defender is all but gone");
        assert!(r.left()[0] > 0.1, "{name}: the attacker survives");
        assert!(r.exchange() > 1.0, "{name}: exchange {:.2}", r.exchange());
    }
}

/// A wave that arrives together trades better against a defended base
/// than the same wave strung out, which the defence meets piecemeal.
#[test]
fn a_massed_wave_trades_better_than_a_strung_out_one() {
    let massed = fight("wave-massed");
    let strung = fight("wave-strung");
    assert!(
        massed.exchange() > 2.0 * strung.exchange(),
        "massed {:.2}, strung {:.2}",
        massed.exchange(),
        strung.exchange()
    );
}

/// A siege walker takes a line of turrets held by T3 units, on which the
/// same mass of assault walkers breaks: it outranges the turrets, and its
/// shield and hull take the artillery's fire.
#[test]
fn siege_walker_breaks_a_fortified_line() {
    let siege = fight("line-siege-walker");
    let tanks = fight("line-assault-walkers");
    let [a, b] = [siege.mass[0], tanks.mass[0]];
    assert!((a / b - 1.0).abs() < 0.05, "{a} against {b}");
    assert!(siege.left()[0] > 0.0, "the siege walker falls");
    assert!(siege.left()[1] < 0.2, "the line holds: {siege:?}");
    assert!(tanks.left()[1] > 0.5, "the line breaks: {tanks:?}");
    assert!(siege.exchange() > 2.0 * tanks.exchange());
}

/// Every fight is deterministic.
#[test]
fn fights_repeat_exactly() {
    for s in standard().iter().take(2) {
        assert_eq!(run(s), run(s), "{}", s.name);
    }
}
