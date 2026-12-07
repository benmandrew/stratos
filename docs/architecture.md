# Architecture

Claude makes the technical decisions recorded here. Items marked *pending* wait on a game-design decision in [game-design.md](game-design.md).

## Crates

The simulation is a headless Rust crate with no rendering dependencies. The client depends on the simulation; the simulation depends on nothing in the client.

The client is a Bevy application. It owns the window, input, UI, audio, assets and terrain rendering. Units and their strategic icons have no Bevy entities: they are drawn through a custom instanced render path, one draw call per mesh, and the vertex shader interpolates each unit between its previous and current state. Structures, wrecks and shields are one entity each; projectiles, beams and health bars are gizmo lines.

The client's `--screenshot PATH` renders offscreen to a 1,600 × 900 image with no window, so visual checks work while the display is locked.

## Build profiles

- **`fast`.** The release profile with *incremental compilation*, for the local edit, build and test loop. After a one-line edit in `sim`, the test binaries rebuild in 4 s instead of 18 s; after one in `client`, in 1.8 s instead of 5.6 s. The mean tick is about 2% slower: 5.14 ms against 5.05 ms in the combat benchmark, and 6.51 ms against 6.40 ms in the economy benchmark. A clean build takes 291 s against 316 s, and the quick test run takes 11 s in both.
- **`release`.** CI, the benchmarks and every timing in this file use it.
- **Measurement.** On 8 cores, with other builds holding the load average at 9 to 15, so absolute times are high; both profiles ran under the same load. The commands were `cargo test --workspace --profile <p> --no-run` and `cargo run --profile <p> -p sim --example bench [-- --economy]`.
- **Feature sets.** Cargo unifies dependency features over the packages a command selects, and the test-only dependencies of `sim` and `ai` turn on features in `rand`, `getrandom`, `rustix`, `regex-automata`, `regex-syntax` and `memchr` that `cargo run -p client` leaves off. Each differing feature changes the hash of every crate built on it, so the client and the workspace tests each built their own Bevy. Every member therefore depends on `crates/workspace-hack`, which turns on the union. `tools/check_feature_sets.sh` fails if the client, test and workspace builds differ; run it after changing a dependency. `-p sim` builds still compile about 15 small crates of their own.
- **Worktrees.** A new worktree gets a copy-on-write clone of the main checkout's `target/`, so its first build reuses what the main checkout has built. Before starting worktree agents, build `main` in the main checkout with `cargo nextest run --workspace --cargo-profile fast --no-run` and `cargo build --release -p client`.
- **Caching.** With sccache, a clean release build took 28 s with a full cache against 295 s with an empty one. CI gets the same saving from `Swatinem/rust-cache`, which restores compiled dependencies, so it does not use sccache.

## Client frame loop

- **Simulation thread.** Ticks run on a thread of their own, with their own `rayon` pool, so a slow tick does not stall frames. At each fixed step the client waits for the tick in flight, reads the new state in a short *tick window*, and marks the next tick as due. At the end of the frame, after every system that uses the game, it hands the game to the thread for that tick. A tick usually finishes within one or two frames. A frame with several fixed steps, at high game speed, runs the extra ticks on the main thread.
- **While the game is away.** Systems that read the game belong to one system set that runs only while the game is on the main thread; entities and text keep what they last showed. Gizmos those systems draw are held and drawn again. A frame with mouse or key input waits for the game, so no input is lost.
- **Frame snapshot.** The tick window copies what is drawn every frame into a snapshot: each unit's previous and current position and heading, health, aim and goal, and the projectiles and beams the viewpoint sees. Interpolated drawing and picking units with the mouse read only the snapshot, because between ticks the game may already hold the next tick. A load or seek resets the snapshot, and the unit views and effects drop what they kept from before.
- **Fast-forward.** The client's fast-forward to `--start-tick` runs inside a `rayon` pool of its own. From the main thread, each parallel call that splits would wait for a worker to wake. Fast-forwarding the demo to tick 16,800 took 3.72 s before this change, and takes 1.18 s with the pool, the faster spatial grid and no state hash (`client --start-tick 16800 --screenshot PATH`, without a scene cache).
- **Latency.** Commands given during one tick interval run in the next tick, so an order shows on screen one tick (100 ms) later than with ticks on the main thread.
- **Measured.** In the 15,000-unit battle with the simulation running (`client --battle --frame-bench-live 1000`), the mean frame time is 6.0 ms and p95 7.5 ms, against 6.1 ms and 11.4 ms with ticks on the main thread. The worst frame is 19–27 ms running and 20 ms paused, so it is not tick time; its cause is not yet found.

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
8. Hash the state. `Sim::tick_unhashed` leaves this phase out for callers that discard the hash; the client uses it when it records no replay.

## Commands

The log orders commands by tick, player and sequence. A command for a tick that has already run is refused. A command naming a dead, stale or foreign unit, or a non-finite point, is ignored; points outside the map are clamped. `DebugSpawn` and `DebugKill` exist for tests and the demo, and queue events for phase 6 like any other spawn or death. Spawns sort after every event on an existing entity, so a tick's deaths apply before its spawns.

`AttackBlip` names its target by a blip key instead of a handle. Phase 1 finds the key by hashing every enemy row's ID, since the key cannot be inverted, and then applies it as `Attack`. Every attack order, by handle or by key, ends in phase 2 once its player loses the target: a unit off radar and out of vision, or a structure undetected and not remembered. The units stop as for a dead target.

## Entity storage

Each entity kind (unit, structure, projectile) has its own dense *structure-of-arrays* storage, addressed by *generational handles*. Removal is swap-remove. A general entity component system (ECS) crate is not used, because the kinds are few and their components are known at compile time.

## Hash

A word-wise 64-bit hash. Each component column is cut into 2,048-row chunks, the chunks are hashed in parallel, and the chunk digests are combined in a fixed order, so the result does not depend on thread count. The hash covers seed, tick, heightmap digest, entity counters, every dense row of units, structures, projectiles and wrecks, the slot generations and the free lists. The command log is input, and beams and impacts are per-tick output, so none of them is hashed. At 16,000 units in combat the hash takes 1.6 ms of a 4.8 ms tick.

## Parallelism

Each phase runs as a `rayon` parallel iteration over the dense arrays, and each item writes only to its own row. Effects on other entities go into per-thread event buffers. Phase 6 sorts the merged buffers by target ID, source ID and sequence number before applying them, so the result does not depend on how `rayon` split the work.

## Spatial grid

A uniform grid of 64 m cells, rebuilt every tick with a counting sort over cell index, with separate layers for land and air. Target acquisition, local avoidance and projectile hit tests all query it. Profiling picked the cell size: the mean rebuild took 2.9 ms at 24 m, 2.0 ms at 32 m, 0.8 ms at 64 m and 0.6 ms at 96 m, while movement time barely changed.

Each cell counts its units at its own index, a prefix sum turns the counts into run ends, and units are scattered in reverse row order, so each cell's cursor ends at its start and lists its units by row. The prefix sum fills blocks of 16 empty cells with the running total, and runs on one thread below 65,536 cells. A layer that was empty and stays empty is neither cleared nor summed. In the combat benchmark the mean rebuild fell from 0.78–0.82 ms to 0.30–0.37 ms; on the 10 km demo map, with 187 units, from 119 µs to 7.5 µs.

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
- **Weapon kinds.** Direct fire (straight, with linear lead; against aircraft, a lead along the arc of their turn from the last tick, with the flight time rounded up to whole ticks because shots are tested against where targets stand at the end of each tick), ballistic (analytic gravity arc, area damage), homing (turn-rate limited), bomb (released when the predicted landing point is on the target) and instant hit (optionally a sustained beam). Shells with a blast radius have a proximity fuse against aircraft, without which linear lead misses circling aircraft. In a dogfight of 8 interceptors against 8 circling ones, 98% of shots hit, against 89% with linear lead. Shots that miss can still hit terrain.
- **Line of fire.** Direct-fire and instant-hit weapons need a clear straight line from the shooter's centre, or a turret's gun, to the target's aim point. The line is sampled against the heightmap every 10 m, from the shooter to where the line enters the target's bounding sphere or box, and stops at the first blocked sample. A search tests at most the 8 nearest candidates and takes the first with a clear line. A held target is rechecked on scan ticks, and every shot or beam tick checks again. Ballistic, homing and bomb weapons need no line. In the combat benchmark the targeting phase rises from 0.84 ms to 0.93 ms and the mean tick does not change; in the economy benchmark the mean tick rises from 6.57 ms to 6.72 ms. Ridges narrower than 10 m can be missed.
- **Projectiles.** Their own dense storage without handles. Fired in phase 4, created in phase 6, so they first fly on the next tick. Phase 5 moves them and sweeps each step against unit bounding spheres through the spatial grid and against the heightmap, in parallel. Finished rows are removed by an order-keeping compaction.
- **Instant-hit weapons.** Resolved in phase 4 when they fire. A ray is cast through the spatial grid and the heightmap, and the first enemy unit or terrain cell it meets takes the hit.
- **Orders.** An attack group re-aims every 10 ticks when its target has moved more than 40 m. Aircraft chase their targets unless on a plain move order.
- **Shields.** Each shield generator carries a shield with a radius and a hit-point pool, registered in a shield layer of the spatial grid. Projectile hit tests, bombs and instant-hit rays test enemy shield spheres before units and terrain. A shot fired from inside a shield passes out through it, and friendly shots pass through. A shield hit absorbs the whole shot, with no blast. A shield whose pool reaches zero drops, and returns at half its pool after a delay. A shield without energy for its upkeep is held down.
- **Long-range weapons.** Weapons with a range over 2 km rescan every 10 ticks instead of every 5. A search reaching 2,048 m or more walks rings of 1,024 m blocks instead of 64 m cells, and skips each block that holds only its own side's units; each layer's block owner masks are built on the first such search after the grid rebuild. It still visits every enemy nearer than its final best, so it finds the same targets. Its structure search walks the structure rows instead of the cells when the cells outnumber them. In the economy benchmark, with 32 long-range guns, the targeting phase fell from 1.62–1.69 ms to 1.29 ms and the mean tick from 6.42–6.75 ms to 6.01–6.07 ms, with the same final state hash.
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

Reclaim searches read a wreck grid of 128 m cells, each a doubly linked list of wreck slots, so phase 6 adds or removes a wreck in constant time. A search picks the wreck with mass nearest the point within its radius, ties to the lower entity ID, as the linear scan it replaced did. The grid is derived data in `Sim`, neither saved nor hashed; after a load the first search rebuilds it. In the economy benchmark, which ends with 12,586 wrecks and the same state hash, the engineer phase fell from 48 µs to 31–37 µs in the two runs under the lightest load.

## Intel

- **Grids.** Each player has its own visibility grid with 40 m cells and two flags per cell: vision and radar. A 40 km map gives 1,000 × 1,000 cells, 1 MB per player. Grids are allocated only for players that need one.
- **Rebuild.** Every 5 ticks, in an intel phase after the spatial grid. Each player is one parallel task, split into 64-row strips. Each circle is stamped from a stencil of row runs, centred on the centre of its source's cell, so intel is accurate to about 28 m. Only the widest circle per cell is stamped. The phase averages 118 µs and its rebuild ticks 0.6 ms at 16,000 units.
- **Targeting.** Target acquisition reads the attacker's owner's grid. Direct-fire, instant-hit and bomb weapons need vision; artillery and homing weapons accept radar, with 3× spread on radar-only targets. A weapon checks again as it fires, so one that needs vision holds its fire at a target that moved out of vision during the tick. Attack orders need detection, or a ghost for structures.
- **Ghosts.** Remembered enemy structures are game state. The state hash covers them and a digest of each grid.
- **View API.** `Sim::view_for(player)` returns copies only: own units and structures, enemies in vision, blips with a position and a key only, ghosts out of vision, and wrecks in vision. An own unit's attack order on a target out of vision shows the target's blip key, not its handle. A property test checks that no hidden enemy data leaks through it. The client and the M8 AI read the game through this view.
- **Blip keys.** A blip's key is the counter-based hash of the match seed, the viewer and the entity ID. It hides the ID, handle, type and owner, differs between viewers, and stays the same while the entity lives, so an order on a blip goes on once vision identifies it. The key adds no state and no save field. It is opaque, not secret: code that knows the seed and the hash could match keys to IDs, which the AI does not do.
- **Radar upkeep.** All or nothing: a radar without energy goes dark, and restarts once storage holds 5 s of its upkeep.
- **Fog.** The client draws the viewpoint's grid as a layer over the terrain from a two-channel mask, vision and radar, with one texel per cell. After each rebuild the CPU blurs the mask with a 5 × 5 binomial kernel, summing both channels at once in one 32-bit word per cell; this takes 0.7 ms on a 1,000 × 1,000 grid, against 1.0 ms for the old per-cell copy. The fog's shader filters it again with a cubic B-spline from 4 bilinear taps and sharpens the result into an edge about 40 m wide, centred on the cell boundary, so the 40 m steps show as round, soft edges. Over blue's base in the demo (`client --play --start-tick 3000 --zoom close --focus base --distance 1200`), the mean frame takes 3.9–4.0 ms against 4.3 ms before, paused (`--frame-bench 1000`) or running (`--frame-bench-live 1000`). The fog material is registered with the pipeline warm-up.
- **Client.** Through a player's eyes, the debug HUD counts only the units the viewpoint shows, takes an enemy's factory tier from structures in vision or remembered as ghosts, and leaves out enemy losses. Selected units and structures that the viewpoint stops showing leave the selection. The all-seeing spectator shows everything.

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

- **Format.** Hand-written, little-endian, fixed-width fields, floats as their bits, and no serialisation crate. Each file starts with an 8-byte magic, a `u32` format version and a `u64` balance fingerprint, and ends with a `u64` checksum of its body. The fingerprint hashes the `Debug` text of the unit and structure type tables, weapons and shields included, with the economy, wreck, defeat and intel constants, so a file written with other balance data is refused with its own error instead of diverging on playback. Changes to the simulation's code are not covered. A save (`STRGSAVE`) holds who controls each player, a client section that the simulation stores but neither reads nor hashes, the state hash, seed and tick, a map recipe (generator inputs) in place of the heights, every entity table, the economy, factory groups, intel grids (run-length encoded) with ghosts, the match state, queued events and pending commands.
- **Loading.** Checks the checksum, decodes, validates types, owners, column lengths, slot tables and intel digests, runs the sim's invariant checks, rebuilds the derived grids (navigation, structure, shield, spatial), and compares the state hash. Each failure has its own error. Validation also covers every stored route against the navigation grid, move flags, entity and group ID counters, and points on the map, so a file crafted with a matching hash cannot make loading or the ticks after it panic. Every length is checked against the bytes left before anything is allocated, and a map recipe is at most 40 km across. A test mutates 3,000 saves and 600 replays at random, with the checksum recomputed and the hash check off, and checks that each is refused or loads and runs on without a panic; an exploratory run of 200,000 mutated saves found no panic after these checks. Derived caches such as flow fields are not saved; they are pure functions, so continuation is exact.
- **Client counts.** The HUD's loss counts come from the simulation, which counts each player's dead units as hashed state, so they survive a load, a replay seek and a replay that starts mid-match. The demo's wave counts belong to its script, so the client writes them to the save's client section and restores them on load.
- **AI.** The driver is flushed before a save. The AI keeps no state beyond its snapshot, so a new driver after load continues exactly.
- **Replays.** A replay (`STRGRPLY`) holds a starting save, the start and end ticks, the low 32 bits of every tick's hash, the full 64-bit final hash, and the full command log, AI commands included. Playback runs no AI and no demo script, reports the first divergent tick, and keeps a snapshot every 600 ticks for seeking backwards, deflated at the fastest level (`miniz_oxide`). In a 5-minute recording of the 16,000-unit combat benchmark (`cargo run --release -p sim --example bench -- 3000 --replay`), the snapshots take 2.9 MB instead of 8.1 MB, 0.57 MB per game-minute instead of 1.61, and the worst seek back, to the tick before a snapshot, takes 6.2 s against 6.7 s: running 599 ticks dominates it, not inflating. Both runs were back to back with a load average of 30 to 60. The client records each match to a new file in `replays/`, named by its UTC start time, copies the newest to `replays/latest.replay`, and keeps the newest 50; a load during a match starts a new file. `--record PATH` names one file instead.
- **Sizes.** A save at 16,000 units on a 40 km map is 2.7 to 3.0 MB, written in 5 to 8 ms and loaded in about 340 ms, mostly rebuilding the navigation grid. Replays take 6 to 8 KB per game-minute.
- **Cross-architecture check.** `replay-check` replays files headlessly and exits non-zero on divergence. CI records AI-only matches on x86-64 Linux, checks them on x86-64 Linux, ARM Linux and ARM macOS, and compares the final hashes. Locally, 9 replays (about 108,000 ticks) recorded on arm64 gave identical hashes under Rosetta on x86-64.

## Graphics

- **Models.** Built in Rust code from parametric parts (boxes, wedges, extrusions, cylinders of at most 6 sides), with UVs and tangents, so the repository holds no binary model files. Edges are hard and unbevelled; surface detail comes from the normal-mapped texture arrays. Each unit and structure type has one model, shared by every player: a body and an optional turret. Models are in metres, nose along +x. Units stay under 2,000 vertices and structures under 3,000; all unit and structure meshes together hold 23,172, against 51,964 with bevels.
- **Textures.** Generated procedurally at start-up into two texture arrays of 256 × 256 layers with full mip chains, one layer per surface (plate, detail, stripe, trim, tread, glow). The albedo array carries panel lines, rivets, vents and wear, with the team mask in alpha; the normal array is derived from the same height pattern. Each vertex carries its layer and glow in a second UV set and its shade in the vertex colour.
- **Material.** A WESL extension of `StandardMaterial` tints masked texels with the player's colour and adds the glow as emission, so there is one material per player and no per-player mesh.
- **Turrets.** Turn at 2.5 rad/s towards their first weapon's target. A unit's turret is an instance of its own, turned once per tick and interpolated like the body; it returns to the front when idle. A structure's turret is a child entity and holds its bearing when idle.
- **Instancing.** After each tick, every unit the viewpoint shows becomes one 64-byte instance (previous and current position and heading, turret pivot and yaw, team) in a list per mesh: a body, turret and low-detail list per unit type, and three icon lists. Each frame, after Bevy updates the camera's frustum, the instances whose bounding sphere for the whole tick meets the frustum are copied into the batches that are uploaded; this runs only when the lists or the frustum have changed. Batches are drawn in the transparent phase, opaque and with depth writes, sorted before every truly transparent item, and lit with the team material's atlas and lighting. In the battle view about 1,900 of 16,000 instances survive culling. Without culling, instancing was slower than one entity per unit (8.1–8.5 ms against 5.3 ms paused), because the GPU also drew every unit off screen.
- **Detail levels.** Beyond 600 m from the camera a unit draws a low-detail mesh: plain boxes round the 12 parts of its model with the most surface, 288 vertices at most, turret included. It switches back nearer than 520 m.
- **Structures.** Each stands on a plinth at the height of the highest ground under it. Where the ground falls away further than the plinth reaches, a foundation fills the gap. Sites and ghosts keep their translucent materials.
- **Wrecks.** The unit's or structure's own model, turret included, with a scorched material.
- **Pipeline warm-up.** Bevy compiles a render pipeline the first time a draw needs it, and on macOS it compiles on the render thread, so that frame stalls. Without a warm-up, the first zoom in from the strategic view compiled 4 pipelines (the team material, lit instanced models and two kinds of gizmo line) and its slowest frame took 62 to 170 ms. At start-up the client therefore draws every registered mesh and material pair, one model and one icon instance, and a transparent line and circle. They sit a kilometre under the middle of the map at a thousandth of their size, and stay until the pipeline cache is idle, after at least 10 frames. A module that adds a new mesh and material pair registers it with `WarmUp::add` during `Startup`. With the warm-up, the slowest frame after the first zoom in takes 4.8 to 5.5 ms, against a median of 3.5 to 3.8 ms (`client --battle --zoom-bench 4`).
- **Frame cost.** In the paused battle (`client --battle --frame-bench 1000`) the mean frame takes 5.1 ms, against 5.3 ms with one entity per unit; with no units drawn it takes 4.5 ms. A Chrome trace (`--features trace`, summarised by `tools/trace_summary.py`) shows Bevy's render thread as the limit, at 4.5 ms per frame against 3.5 ms for the main schedule: submitting command buffers takes 1.25 ms, mesh allocation 0.43 ms, and preparing gizmo lines 0.42 ms. Gizmo lines for projectiles, health bars and altitude are the next cost to move to instanced geometry.
- **Profiling.** `--frame-bench N` reports mean, median, p95 and worst frame time over N frames with the simulation paused, and the mean with the GPU drained; `--frame-bench-live N` keeps the simulation running. `--zoom-bench N` flips the camera across the strategic threshold N times, prints the slowest frame after each switch, and fails if a pipeline compiles on a switch. The `profiling` Cargo profile is release with line tables, for samplers such as `samply`, whose profiles `tools/samply_summary.py` summarises. `tools/trace_summary.py` totals a Chrome trace's spans per thread, and `tools/trace_worst.py` lists its slowest frames with the spans that overlap them.
- **Scene cache.** Offscreen runs save the fast-forwarded battle or demo beside the executable, keyed by a hash of the simulation, AI and scene sources computed in the client's build script, and load it on later runs.

## Terrain and camera

- **Heightmap.** `u16` heights at 10 m spacing, in steps of 1/64 m, so 0 to about 1,024 m. A power-of-two step makes the conversion to metres exact. A 40 km map is 4,001 × 4,001 samples, 32 MB. Generating one takes 149 ms.
- **Coordinates.** z is up. Headings are radians, counter-clockwise from +x.
- **Terrain rendering.** Chunked quadtree level of detail (LOD), so the full map fits on screen at maximum zoom-out.
- **Strategic zoom.** The camera zooms continuously. Past a set distance, units and structures switch to screen-space icons 16 logical pixels tall. Each icon is a flat mesh built in code (`client/src/icons.rs`) with three layers a thousandth of the icon's size apart along the view axis: a black outline, a white fill, and black markings and tier bars. The shader or material multiplies the vertex colour by the player's colour. Unit icons are one instanced batch per unit type, at most 144 vertices each. With 15,200 icons on screen (`client --gallery instanced --distance 2600 --frame-bench 600`) the mean frame takes 2.9 to 3.2 ms.

## Controls and feedback

[controls.md](controls.md) lists every key binding.

- **Input.** Clicks and orders stay in `select.rs`, the interface in `ui.rs`, and other keys in `controls.rs`: stop and cancel, control groups, idle engineers, camera jumps, bookmarks and the key help. Control groups and bookmarks are client state, not saved.
- **Messages.** Each order the viewer gives writes an `OrderEvent` (kind, player, ground point, count), one per kind of order in a click. Notices and alerts write `NoticeEvent` and `AlertEvent`. The order markers read them, and so can sound or anything else, with a `MessageReader`.
- **Notices and alerts.** The simulation gives no events for finished structures, new units, upgrades or hits. After each tick, in the tick window, the client compares the player's own entities with the last tick it saw: a structure now complete has finished, a changed type is a done upgrade, a unit ID above the highest seen is a new unit, and a drop in health is a hit. The commander's health comes from the frame snapshot, the structures' from the game. Alerts of one kind come at most once per 8 s of game time. The text goes to the status line, where an alert holds for 3 s against lesser notices.
- **Idle engineers.** Counted once per tick through `Sim::view_for`: engineers with no jobs whose position did not change in the last tick.
- **Drawing.** Order markers and range rings read only the frame snapshot and are drawn every frame; engineer job queues and structure range rings read the game and are held gizmos. Selected units whose rings of one range would fall in one cell half that range across share one ring, and at most 48 are drawn, so a massed selection shows the outline of its reach.
