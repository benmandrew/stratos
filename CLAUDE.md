# Stratos

Single-player real-time strategy game against AI opponents, in the style of Supreme Commander: Forged Alliance. The design is under discussion.

## Working agreement

Claude makes technical decisions on its own recommendations and records them in `docs/architecture.md`. Game-design decisions go to the user first, and are recorded in `docs/game-design.md` once agreed. When the user is away, Claude makes design calls within the agreed principles and lists each under "Provisional" in `docs/game-design.md` for later review.

Each milestone in `PLAN.md` ends with comprehensive tests, a review, signed commits, and a fast-forward merge into `main`.

## Checks

- `cargo nextest run --workspace --cargo-profile fast` is the quick loop; it leaves out the match-length tests listed in `.config/nextest.toml`. `--profile full`, and CI, run everything. The `fast` Cargo profile is release with incremental compilation (see "Build profiles" in `docs/architecture.md`); benchmarks and CI use `--release`.
- Match-length tests record each pass in `target/test-cache/`, keyed by a hash of the test binary, and skip a test that binary has passed. `STRATOS_TEST_CACHE=off` runs them all, as CI does.
- Balance is measured over many seeds with `cargo run --release -p ai --example balance -- sweep`, and in set-piece fights with `-- scenarios`; tests do not assert balance targets. For two factions, add `--both --verdict`, which stops as soon as the result is clear. See "Balance measurement" in `docs/architecture.md`.
- The client's offscreen runs (`client dev shot`, `client dev bench`) cache the fast-forwarded battle or demo in `target/release/scene-cache/`, keyed by a hash of the sources that decide it, so repeat runs skip the fast-forward.

## Constraints

- The simulation is a headless, deterministic Rust crate with no dependency on the client.
- The simulation ticks at a fixed 10 Hz. The Bevy client interpolates between states.
- Target scale is 8 players × 2,000 units.

@docs/architecture.md
@docs/game-design.md

The rules of the three factions are in `docs/factions.md`; read it before work on a faction.
