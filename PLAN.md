# Plan

Each milestone ends with passing tests and a commit. Performance is measured from milestone 1 onwards with the 16,000-unit benchmark, against the 100 ms tick budget.

## M1: Simulation core

A headless simulation crate with placeholder units that move on a heightmap, deterministically.

- [ ] Cargo workspace with a `sim` library crate, pinned to the stable toolchain.
- [ ] Minimal `f32` vector types; transcendental functions from `libm`.
- [ ] Counter-based random generator keyed by seed, tick, entity ID and stream.
- [ ] Dense unit storage with generational handles and swap-remove.
- [ ] Command log, and a tick loop that runs the phases from `docs/architecture.md`.
- [ ] Sorted event buffers resolved in phase 6 (spawns and deaths for now).
- [ ] Heightmap with `u16` heights, and a seeded test-map generator.
- [ ] Placeholder movement: each unit moves straight to its move target at its speed, following terrain height.
- [ ] State hash every tick.
- [ ] Tests: the same log gives the same hashes on repeated runs and with 1 and N `rayon` threads.
- [ ] Fuzz test: random command streams, with invariants checked every tick.
- [ ] Benchmark binary: mean and worst tick time at 16,000 units.

## M2: Minimal Bevy viewer

- [ ] `client` crate: terrain mesh, units as instanced placeholder meshes, interpolation between ticks.
- [ ] Camera with continuous zoom, and icons past the strategic-zoom threshold.
- [ ] Selection and move orders through the command log.

## M3: Movement

- [ ] Spatial grid rebuilt every tick.
- [ ] Navigation grid per clearance class; structures write into it.
- [ ] Sectors, portals, A* over the portal graph, and cached flow fields.
- [ ] Local avoidance and group moves at the slowest member's speed.
- [ ] Aircraft steering.

## M4: Combat

- [ ] Staggered target acquisition.
- [ ] Physical projectiles and instant-hit weapons, with terrain hits.
- [ ] Damage events, deaths and wrecks.

## M5: Economy and building

- [ ] Mass and energy flow economy with storage caps.
- [ ] Mass extractors on deposits, energy generators and storage structures.
- [ ] Engineers, structure placement and co-building.
- [ ] Factories with per-factory tiers, upgrades and factory groups.
- [ ] Reclaim, including area-reclaim and patrol-reclaim orders.

## M6: Intel

- [ ] Visibility grids per player, with vision and radar.
- [ ] Targeting rules for direct fire and for artillery and missiles.
- [ ] Fog of war and radar blips in the client.

## M7: Commanders and strategic weapons

- [ ] Commander unit, defeat and staggered destruction.
- [ ] Shield generators.
- [ ] Long-range artillery.

## M8: AI

- [ ] Fog-filtered snapshots and command scheduling on worker threads.
- [ ] Strategic layer: economy, factory groups and upgrades.
- [ ] Operational layer: armies and objectives.
- [ ] Difficulty through resource multipliers and reaction delay.

## M9: Saves and replays

- [ ] Save and load with hash checks.
- [ ] Replay playback in the client.
- [ ] CI job comparing replay hashes on x86 and ARM.
