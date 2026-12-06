# Architecture

Claude makes the technical decisions recorded here. Items marked *pending* wait on a game-design decision in [game-design.md](game-design.md).

## Crates

The simulation is a headless Rust crate with no rendering dependencies. The client depends on the simulation; the simulation depends on nothing in the client.

The client is a Bevy application. It owns the window, input, UI, audio, assets and terrain rendering. Units, projectiles and strategic icons start as one Bevy entity each, and move to a custom instanced render path if profiling shows the sync cost. On that path the simulation uploads the previous and current snapshot (position and heading per unit) once per tick, and the vertex shader interpolates between them.

The client's `--screenshot PATH` renders offscreen to a 1,600 × 900 image with no window, so visual checks work while the display is locked.

## Determinism

The same seed and command log give the same state on every platform.

- **Floats.** `f32`, using only operations that IEEE 754 defines exactly (add, subtract, multiply, divide, `sqrt`). Transcendental functions come from the `libm` crate, never from `std`. No fast-math flags.
- **Randomness.** A counter-based generator: each random value is a hash of match seed, tick, entity ID and stream number. No shared generator state exists, so parallel phases stay deterministic.
- **Iteration.** No iteration over `HashMap` or `HashSet`. Dense array order is deterministic because every insertion and removal happens in phase 6, in sorted order.
- **Command log.** It records every player's commands, the AI's included. The AI therefore runs on its own threads with flexible time budgets, and replays still reproduce exactly.
- **Checking.** The simulation hashes its state every tick. CI replays the same logs on x86 and ARM and compares the hashes. Fuzz tests generate random command streams and check invariants every tick.

## Tick

The simulation runs at a fixed 10 Hz, so each tick has a budget of 100 ms. The client interpolates between the last two states at its own frame rate. Each tick runs these phases in order:

1. Apply this tick's commands from the log.
2. Unit logic: order handling, target acquisition and path requests.
3. Movement.
4. Weapons fire, which queues projectile spawns.
5. Projectile flight and hit tests, which queue damage events.
6. Resolve queued events (damage, deaths, spawns) in sorted order.
7. Economy: income, then drain from each builder at its build rate.
8. Hash the state.

## Commands

The log orders commands by tick, player and sequence. A command for a tick that has already run is refused. A command naming a dead, stale or foreign unit, or a non-finite point, is ignored; points outside the map are clamped. `DebugSpawn` and `DebugKill` exist for tests and the demo, and queue events for phase 6 like any other spawn or death. Spawns sort after every event on an existing entity, so a tick's deaths apply before its spawns.

## Entity storage

Each entity kind (unit, structure, projectile) has its own dense *structure-of-arrays* storage, addressed by *generational handles*. Removal is swap-remove. A general entity component system (ECS) crate is not used, because the kinds are few and their components are known at compile time.

## Hash

A word-wise 64-bit hash. Each component column is cut into 2,048-row chunks, the chunks are hashed in parallel, and the chunk digests are combined in a fixed order, so the result does not depend on thread count. The hash covers seed, tick, heightmap digest, entity counters, every dense row of units, structures, projectiles and wrecks, the slot generations and the free lists. The command log is input, and beams and impacts are per-tick output, so none of them is hashed. At 16,000 units in combat the hash takes 1.6 ms of a 4.8 ms tick.

## Parallelism

Each phase runs as a `rayon` parallel iteration over the dense arrays, and each item writes only to its own row. Effects on other entities go into per-thread event buffers. Phase 6 sorts the merged buffers by target ID, source ID and sequence number before applying them, so the result does not depend on how `rayon` split the work.

## Spatial grid

A uniform grid of 64 m cells, rebuilt every tick with a counting sort over cell index, with separate layers for land and air. Target acquisition, local avoidance and projectile hit tests all query it. Profiling picked the cell size: the mean rebuild took 2.9 ms at 24 m, 2.0 ms at 32 m, 0.8 ms at 64 m and 0.6 ms at 96 m, while movement time barely changed.

## Movement

- **Unit types.** A static table gives each type its movement layer (land or air), footprint radius, maximum speed and turn rate. The current types are placeholders: small, medium and large land units, and one aircraft.
- **Navigation grid.** 10 m cells over the heightmap, for the land layer only; aircraft need none. A cell is blocked when its slope exceeds 0.5 (about 27°) or a structure covers it. Instead of one grid per footprint size, a single *clearance field* holds each cell's distance to the nearest blocked cell, capped at 3; small, medium and large units need clearance 1, 2 and 3. Structure changes are batched and refreshed once per tick, locally, and the result matches a full rebuild. The layer set stays generic so naval, hover and amphibious layers can be added later.
- **Pathfinding.** Hierarchical. The grid splits into sectors of 32 × 32 cells joined by *portals* per clearance class. A* runs over the portal graph, then *flow fields* cover the sectors along the route. A flow field is a pure function of the grid, sector, target and class, so caching and eviction cannot affect determinism. Each field starts its exit cells at their distance to the next step's target, so routes run diagonally instead of hugging sector edges. Before movement, the needed fields are collected, sorted, deduplicated and computed in parallel; movement only reads the cache. The cache is a `BTreeMap`, evicts fields unused for 300 ticks once it holds more than 4,096, and is excluded from the state hash. Unreachable goals resolve to the nearest reachable point.
- **Structure changes.** A change invalidates cached fields in the affected sectors, and every group replans its route. Replanning every group will cost too much once bases build continuously; M5 must limit it to routes through affected sectors.
- **Local avoidance.** Separation steering from neighbours found through the spatial grid. Land units never enter blocked cells.
- **Group moves.** All units in one move command form a group. Each unit gets a formation slot around the target, spaced at twice the largest member radius plus 4 m (land) or 30 m (air). The group moves at the speed of its slowest member, and units steer to their slot near the end.
- **Air.** No grid pathfinding. Aircraft steer directly, within turn-rate limits, at 60 m above terrain, and circle their destination at 1.3 times their turn radius.
- **Cost.** At 16,000 units (10% aircraft) on a 40 km map with ridges and 96 structures, the mean tick is 7.6 ms on 8 threads (`cargo run --release -p sim --example bench`). Path planning spikes to 22 ms when many long orders arrive in one tick. The serial state hash takes 3.2 ms, the largest phase; M4 replaces it with a word-wise hash over chunks hashed in parallel and combined in a fixed order.

## Combat

- **Unit table.** Each type has tier, layer, footprint, health, speed, turn rate, mass, energy, build time and weapons. Tests enforce the design rules on it: combat value per mass (√(health × DPS) / mass) rises about 1.3× at T2 and 1.7× at T3, anti-air cannot hit ground, and artillery and missiles outrange direct fire. [units.md](units.md) lists the values.
- **Target acquisition.** Each armed unit rescans every 5 ticks, offset by its ID modulo 5, with a nearest-first ring search through the spatial grid. It keeps a target while it stays valid and in range, and breaks ties by entity ID.
- **Weapon kinds.** Direct fire (straight, with linear lead), ballistic (analytic gravity arc, area damage), homing (turn-rate limited), bomb (released when the predicted landing point is on the target) and instant hit (optionally a sustained beam). Shells with a blast radius have a proximity fuse against aircraft, without which linear lead misses circling aircraft. Shots that miss can still hit terrain.
- **Line of fire.** Direct-fire and instant-hit weapons need a clear straight line from the shooter's centre, or a turret's gun, to the target's aim point. The line is sampled against the heightmap every 10 m, from the shooter to where the line enters the target's bounding sphere or box, and stops at the first blocked sample. A search tests at most the 8 nearest candidates and takes the first with a clear line. A held target is rechecked on scan ticks, and every shot or beam tick checks again. Ballistic, homing and bomb weapons need no line. In the combat benchmark the targeting phase rises from 0.84 ms to 0.93 ms and the mean tick does not change; in the economy benchmark the mean tick rises from 6.57 ms to 6.72 ms. Ridges narrower than 10 m can be missed.
- **Projectiles.** Their own dense storage without handles. Fired in phase 4, created in phase 6, so they first fly on the next tick. Phase 5 moves them and sweeps each step against unit bounding spheres through the spatial grid and against the heightmap, in parallel. Finished rows are removed by an order-keeping compaction.
- **Instant-hit weapons.** Resolved in phase 4 when they fire. A ray is cast through the spatial grid and the heightmap, and the first enemy unit or terrain cell it meets takes the hit.
- **Orders.** An attack group re-aims every 10 ticks when its target has moved more than 40 m. Aircraft chase their targets unless on a plain move order.
- **Shields.** Each shield generator carries a shield with a radius and a hit-point pool, registered in a shield layer of the spatial grid. Projectile hit tests, bombs and instant-hit rays test enemy shield spheres before units and terrain. A shot fired from inside a shield passes out through it, and friendly shots pass through. A shield hit absorbs the whole shot, with no blast. A shield whose pool reaches zero drops, and returns at half its pool after a delay. A shield without energy for its upkeep is held down.
- **Long-range weapons.** Weapons with a range over 2 km rescan every 10 ticks instead of every 5. An idle long-range gun still searches its whole 12 km ring, about 0.4 ms per tick for 32 guns; a coarse occupancy grid would cut this.
- **Damage.** Queued as events and resolved in phase 6. A unit at zero health dies there and leaves a wreck.
- **Cost.** At 16,000 units in two opposing forces, with up to 4,373 projectiles in flight, the mean tick is 4.8 ms on 8 threads and the worst 51 ms (`cargo run --release -p sim --example bench`). The worst tick is the route planner when many orders arrive at once.

## Economy and building

- **Economy phase.** Phase 7 adds income, sums each player's demand, computes the efficiency per resource as min(1, (stored + income) / demand), and drains every consumer at the lower efficiency, in a fixed order.
- **Structures.** Typed, with health, build progress and upgrade progress. A site under construction exists from placement with partial health and blocks the navigation grid. `Sim::check_site` validates footprint, deposit and cap for both commands and the UI ghost.
- **Engineers.** Each engineer holds one job (build, repair, reclaim, area reclaim, patrol reclaim) and walks into range before working. Co-building rates add.
- **Factories.** A factory group owns one queue; each idle member takes the next item its tier allows. Factories spread their exit points so new units do not stack.
- **Replanning.** A structure change invalidates cached flow fields in the sectors it touches, and replans only the group routes through those sectors.
- **Maps.** The test-map generator places mass deposits symmetrically for 2 to 8 start positions: a cluster near each base and contested ones between.
- **Cost.** In the economy benchmark (8 players with about 150 structures each, including shields, long-range artillery and T3 radar, engineers working, and the 16,000-unit combat load) the mean tick is 6.3 ms and the worst 54 ms.
- **Commander.** Each player's commander supplies its base income and storage, so they stop when it dies.

## Wrecks

Wrecks have their own dense storage and need no per-tick update. Each wreck holds a mass value that drains as engineers reclaim it. Wrecks do not block movement or fire, so a death never changes the navigation grid.

## Intel

- **Grids.** Each player has its own visibility grid with 40 m cells and two flags per cell: vision and radar. A 40 km map gives 1,000 × 1,000 cells, 1 MB per player. Grids are allocated only for players that need one.
- **Rebuild.** Every 5 ticks, in an intel phase after the spatial grid. Each player is one parallel task, split into 64-row strips. Each circle is stamped from a stencil of row runs, centred on the centre of its source's cell, so intel is accurate to about 28 m. Only the widest circle per cell is stamped. The phase averages 118 µs and its rebuild ticks 0.6 ms at 16,000 units.
- **Targeting.** Target acquisition reads the attacker's owner's grid. Direct-fire, instant-hit and bomb weapons need vision; artillery and homing weapons accept radar, with 3× spread on radar-only targets. Attack orders need detection, or a ghost for structures.
- **Ghosts.** Remembered enemy structures are game state. The state hash covers them and a digest of each grid.
- **View API.** `Sim::view_for(player)` returns copies only: own units and structures, enemies in vision, blips with position only, ghosts out of vision, and wrecks in vision. A property test checks that no hidden enemy data leaks through it. The client and the M8 AI read the game through this view.
- **Radar upkeep.** All or nothing: a radar without energy goes dark, and restarts once storage holds 5 s of its upkeep.

## Defeat

When a player's last commander dies, phase 6 marks it defeated and gives each of that player's units and structures a destruction tick: the defeat tick plus a fixed delay plus a random offset within the window. The offset comes from the counter-based generator, keyed by seed, defeat tick and entity ID, so the destruction tick is not stored: the hashed defeat tick determines it. Phase 6 destroys each entity when its tick arrives, which leaves a wreck as for any other death. A defeated player's commands are ignored.

At the end of phase 6, if a player fell in that tick and at most one player still stands, the match is over and that player, if any, wins. Players that fall in the same tick fall together, so the result is a draw. The result is final. The match state is hashed.

## AI

The AI is its own crate, `crates/ai`, which depends on the simulation only. Each AI player runs on worker threads outside the simulation. Every 5 ticks, staggered by player number, it receives an immutable `Snapshot`: an owned copy of `Sim::view_for(player)` plus public map data (heightmap, start positions, deposits and a terrain-only navigation grid). The decision function takes only the snapshot, never `&Sim`, so the AI cannot see through fog. It returns commands stamped for a future tick, and those commands enter the command log like the player's. Reaction delay is the gap between the snapshot tick and the command tick, set by difficulty. Resource multipliers apply to the AI player's commander and structure income inside the simulation, and are hashed.

The decision function is a pure function of its snapshot and the match seed. The driver waits for a pending result before running the tick it is stamped for, and before that player's next snapshot, so each snapshot includes the AI's own pending commands. A match is then a pure function of seed, setup and human commands, whatever the thread timing.

The AI has two layers. The strategic layer plans the economy, factory groups and tech upgrades. The operational layer forms armies, picks objectives and issues move and attack orders. Fighting within an engagement is left to the units' own behaviour, as for the player.

In an 8-player AI match on a 20 km map, the mean decision takes 30 to 121 µs per player and the worst 0.6 ms. The armies peak at about 5,100 units at 80 minutes, with a mean sim tick of 2.2 ms (`cargo run --release -p ai --example ai_match -- --players 8 --km 20 --minutes 120`).

## Save and load

A save is the full simulation state serialised to a binary file, with its state hash. Loading checks the hash. The command log continues from the saved tick, so a replay can also start from a save.

- **Format.** Hand-written, little-endian, fixed-width fields, floats as their bits, and no serialisation crate. Each file starts with an 8-byte magic, a `u32` format version and a `u64` checksum. A save (`STRGSAVE`) holds who controls each player, the state hash, seed and tick, a map recipe (generator inputs) in place of the heights, every entity table, the economy, factory groups, intel grids (run-length encoded) with ghosts, the match state, queued events and pending commands.
- **Loading.** Checks the checksum, decodes, validates types, owners, column lengths, slot tables and intel digests, runs the sim's invariant checks, rebuilds the derived grids (navigation, structure, shield, spatial), and compares the state hash. Each failure has its own error. Derived caches such as flow fields are not saved; they are pure functions, so continuation is exact.
- **AI.** The driver is flushed before a save. The AI keeps no state beyond its snapshot, so a new driver after load continues exactly.
- **Replays.** A replay (`STRGRPLY`) holds a starting save, the start and end ticks, the low 32 bits of every tick's hash, the full 64-bit final hash, and the full command log, AI commands included. Playback runs no AI and no demo script, reports the first divergent tick, and keeps a snapshot every 600 ticks for seeking backwards.
- **Sizes.** A save at 16,000 units on a 40 km map is 2.7 to 3.0 MB, written in 5 to 8 ms and loaded in about 340 ms, mostly rebuilding the navigation grid. Replays take 6 to 8 KB per game-minute.
- **Cross-architecture check.** `replay-check` replays files headlessly and exits non-zero on divergence. CI records AI-only matches on x86-64 Linux, checks them on x86-64 Linux, ARM Linux and ARM macOS, and compares the final hashes. Locally, 9 replays (about 108,000 ticks) recorded on arm64 gave identical hashes under Rosetta on x86-64.

## Graphics

- **Models.** Built in Rust code from parametric parts (bevelled boxes, wedges, extrusions, cylinders), with UVs, so the repository holds no binary model files. Each unit and structure type has one mesh, shared by every player.
- **Textures.** Generated procedurally at start-up into a shared atlas: base colour with panel lines, vents and wear, a normal map from the same height pattern, and a mask for the team colour. A material extension tints the masked texels with a per-player colour, so there is one material per player and no per-player mesh.
- **Wrecks.** The unit's own mesh with a scorched material.

## Terrain and camera

- **Heightmap.** `u16` heights at 10 m spacing, in steps of 1/64 m, so 0 to about 1,024 m. A power-of-two step makes the conversion to metres exact. A 40 km map is 4,001 × 4,001 samples, 32 MB. Generating one takes 149 ms.
- **Coordinates.** z is up. Headings are radians, counter-clockwise from +x.
- **Terrain rendering.** Chunked quadtree level of detail (LOD), so the full map fits on screen at maximum zoom-out.
- **Strategic zoom.** The camera zooms continuously. Past a set distance, unit meshes crossfade to screen-space icons: instanced quads with a shape per unit class and a colour per player.
