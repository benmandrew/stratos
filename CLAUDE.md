# Stratos

Single-player real-time strategy game against AI opponents, in the style of Supreme Commander: Forged Alliance. `crates/sim` is the simulation, `crates/ai` the AI players, and `crates/client` the Bevy client.

## Working agreement

- Claude makes technical decisions and records them in `docs/architecture.md`. Keep the docs short: state the design in force and leave measurement histories to commit messages.
- Game-design decisions go to the user first, and are recorded in `docs/game-design.md` once agreed. When the user is away, Claude decides within the agreed principles and lists each call under "Provisional" there.
- Each milestone in `PLAN.md` ends with comprehensive tests, a review, signed commits, and a fast-forward merge into `main`.

## Constraints

- `sim` is headless and does not depend on the client. It ticks at a fixed 10 Hz; the client interpolates.
- `sim` is deterministic on every platform: transcendental functions from `libm`, random values from the counter-based generator, and no iteration over `HashMap` or `HashSet`. Rows are added and removed only in phase 6 of the tick.
- The AI and the client's player view read the game through `Sim::view_for`, so that hidden enemy data does not leak.
- A change to saved state needs a new save format version.
- Target scale is 8 players × 2,000 units.

## Checks

- Quick loop: `cargo nextest run --workspace --cargo-profile fast`. Add `--profile full` for the match-length tests, as CI does. These skip a test that the same binary has passed; `STRATOS_TEST_CACHE=off` runs them all.
- Benchmarks use `--release`.
- Tests do not assert balance. Measure it with `cargo run --release -p ai --example balance -- sweep` or `-- scenarios`.
- After a dependency change, run `tools/check_feature_sets.sh`.

## Reference

Do not load these files by default. When a task touches a subject, list the headings with `grep -n '^## ' FILE` and read only the section you need. Do not add `@` imports to this file.

- `docs/architecture.md`: the design and measured costs of each subsystem, build profiles, worktrees, balance measurement, and the client's `dev` commands.
- `docs/game-design.md`: agreed and provisional design decisions. Read the relevant entries before changing game behaviour.
- `docs/factions.md`: the rules of the three factions. Read it before work on a faction.
- `docs/units.md`: unit values. `docs/controls.md`: key bindings.
- `PLAN.md`: the current plan.
