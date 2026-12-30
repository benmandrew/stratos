# Architecture

Claude makes the technical decisions recorded here. This file holds the design in force, the reasons that are not plain from the code, and the ideas that were tried and rejected. Earlier versions and the measurements behind each change are in its git history, up to `4b5e486`. Add a figure only if someone needs it to make a later decision, and replace old figures instead of adding to them.

Timings are means on 8 threads of a shared machine, so compare only runs made back to back.

## Crates

`sim` is headless and depends on nothing in the client. `ai` depends on `sim` only. `client` is a Bevy application that owns the window, input, UI, audio, assets, and rendering.

Units and their strategic icons have no Bevy entities: a custom instanced render path draws them, one draw call per mesh, and the vertex shader interpolates between the previous and current state. Structures, wrecks, and shields are one entity each. Projectiles, beams, health bars, and the lines down from aircraft are instanced lines on the same path.

`client dev shot PATH` renders offscreen to a 1,600 × 900 image with no window.

## Build profiles

- **`fast`.** Release with incremental compilation, for the local loop. Ticks are about 2% slower than `release`.
- **`release`.** CI, the benchmarks, and every timing in this file.
- **`profiling`.** Release with line tables, for samplers such as `samply`.
- **Feature sets.** Cargo unifies features over the packages a command selects, so differing features would build Bevy twice. Every member depends on `crates/workspace-hack`, which turns on the union. `tools/check_feature_sets.sh` fails if the client, test, and workspace builds differ.
- **Worktrees.** A new worktree gets a copy-on-write clone of the main checkout's `target/`. Before starting worktree agents, build `main` there with `cargo nextest run --workspace --cargo-profile fast --no-run` and `cargo build --release -p client`.
- **Caching.** CI uses `Swatinem/rust-cache`, not sccache.

## Client command line

`crates/client/src/options.rs` defines it with `clap`, built without the colour and terminal-size features.

- **Players' commands.** `client play` (also a bare `client`), `watch`, `replay PATH`, and `load PATH`.
- **Development commands.** `client dev view`, `shot PATH`, `bench N`, `run TICK`, and `export-samples DIR`. All but the last take `--scene`, `--replay`, or `--load`; the default scene is the spectator demo. The starting view's options (`--focus`, `--select`, `--overlay`) exist only on `view`, `shot`, and `bench`.
- **No silent options.** An option that means nothing for a command or scene is an error.
- **No config file.** One line must reproduce a run.

## Client frame loop

- **Simulation thread.** Ticks run on a thread with its own `rayon` pool. At each fixed step the client waits for the tick in flight, reads the new state in a short *tick window*, and marks the next tick as due. At the end of the frame it hands the game over. A frame with several fixed steps runs the extra ticks on the main thread. An order shows on screen one tick later than it would with ticks on the main thread.
- **While the game is away.** Systems that read the game belong to one system set that runs only while the game is on the main thread. Gizmos they draw are held and drawn again. A frame with mouse or key input waits for the game, so no input is lost.
- **Frame snapshot.** The tick window copies what is drawn every frame: each unit's previous and current position and heading, health, aim, and goal, and the visible projectiles and beams. Interpolated drawing and picking read only the snapshot, because the game may already hold the next tick. A load or seek resets it, and the unit views and effects drop what they kept.
- **Fast-forward.** Runs inside a `rayon` pool of its own; from the main thread each parallel call would wait for a worker to wake.
- **Frame time.** The 15,000-unit battle ran at a mean of 6.0 ms with the simulation running, before the light was added (see Graphics). The worst frames come from the operating system's scheduler, so judge them only on a quiet machine.

## Determinism

The same seed and command log give the same state on every platform.

- **Floats.** `f32`, using only operations that IEEE 754 defines exactly (add, subtract, multiply, divide, and `sqrt`). Transcendental functions come from `libm`, never from `std`. No fast-math flags.
- **Randomness.** A counter-based generator: each value is a hash of match seed, tick, entity ID, and stream number. There is no shared generator state.
- **Iteration.** None over `HashMap` or `HashSet`, except to thin out a cache with `retain`, whose test looks at one entry alone. Dense array order is deterministic because every insertion and removal happens in phase 6, in sorted order.
- **Command log.** It records every player's commands, the AI's included, so the AI may run on its own threads.
- **Checking.** The state is hashed every tick. CI replays the same logs on x86 and ARM and compares the hashes. Fuzz tests check invariants on random command streams.
- **Optimisations.** A change meant only to make the simulation faster must leave every state hash the same.

## Tick

10 Hz, so a budget of 100 ms. The phases, in order:

1. Apply this tick's commands from the log.
2. Unit logic: order handling, target acquisition, and path requests. The spatial grid is rebuilt here, and intel every 5 ticks after it.
3. Movement.
4. Weapons fire, which queues projectile spawns.
5. Projectile flight and hit tests, which queue damage events.
6. Resolve queued events (damage, deaths, and spawns) in sorted order.
7. Economy: income, then drain from each builder at its build rate.
8. Hash the state. `Sim::tick_unhashed` leaves this out for callers that discard the hash.

## Commands

The log orders commands by tick, player, and sequence. A command for a past tick is refused. One naming a dead, stale, or foreign unit, or a non-finite point, is ignored; points outside the map are clamped. `DebugSpawn` and `DebugKill` exist for tests and the demo. Spawns sort after every event on an existing entity.

- `Waypoint` carries a move, attack-move, or patrol point with a queue flag and an optional facing. A plain right-click sends `Move` or `AttackMove`.
- `Guard` names an own unit or structure. `Stop` takes units out of their groups, which ends all orders.
- `Load`, `Unload`, `Ferry`, and `SendToFerry` drive transports. `Load` and `Unload` take the queue flag; a ferry never ends, so it replaces other jobs.
- `AttackBlip` names its target by blip key. Phase 1 finds the unit by hashing every enemy row's ID, then applies it as `Attack`.
- Every attack order ends in phase 2 once its player loses the target: a unit off radar and out of vision, or a structure undetected and not remembered.

## Entity storage

Each entity kind has its own dense *structure-of-arrays* storage, addressed by *generational handles*, with swap-remove. There is no general entity component system (ECS) crate, because the kinds are few and known at compile time.

A slot can be *parked*: its row is removed, but it keeps its generation and stays off the free list. Units in a transport or riding rail are parked.

## Hash

A word-wise 64-bit hash. Each column is cut into 2,048-row chunks, hashed in parallel, and combined in a fixed order. It covers seed, tick, heightmap digest, entity counters, every dense row, the slot generations, the free lists, and each faction's state. The command log is input, and beams and impacts are per-tick output, so none of them is hashed. It takes 1.6 ms at 16,000 units.

## Parallelism

Each phase is a `rayon` parallel iteration over the dense arrays, and each item writes only to its own row. Effects on other entities go into per-thread event buffers, which phase 6 merges and sorts by target ID, source ID, and sequence number.

## Spatial grid

A uniform grid of 64 m cells, rebuilt every tick with a counting sort, with separate layers for land and air. Profiling picked the cell size from 24, 32, 64, and 96 m. A bit per occupied cell lets the prefix sum skip empty cells. Each cell lists its units by row.

## Movement

The code is in `crates/sim/src/movement*`.

### Navigation and routes

- **Navigation grid.** 10 m cells, for the land layer only. A cell is blocked when its slope exceeds 0.5 (about 27°) or a structure covers it. One *clearance field* holds each cell's distance to the nearest blocked cell, capped at 6; small, medium, and large units need 1, 2, and 3. Structure changes are batched and refreshed locally once per tick, and must match a full rebuild.
- **Pathfinding.** Sectors of 32 × 32 cells are joined by *portals* per clearance class. A* runs over the portals, then *flow fields* cover the sectors on the route. A field is a pure function of grid, sector, target, and class, so caching cannot affect determinism. Fields are collected, deduplicated, and computed in parallel before movement. The cache evicts fields unused for 300 ticks once it holds more than 4,096. Unreachable goals resolve to the nearest reachable point.
- **Search within a sector.** Dijkstra's algorithm, on rows of 32-bit words with 64 cost buckets. A test compares it with a heap search on 2,000 random sectors.
- **Route costs.** A cell costs 2.6 times an open one at clearance 1, down to 1.1 times at clearance 5. A sector edge under 16 cells wide also costs what its queue is long: 144 m² per land unit of the player on the way over it, divided by its width, so a large army spreads over several gaps. Queues are counted at sector edges only, so two gaps in the middle of one sector look alike.
- **Counting the queues.** `Crowds` counts nothing until a search asks about a narrow edge.
- **Kept routes.** `RouteCache` holds up to 4,096 routes by clearance class, start cell, and exact goal, until the grid changes. It plans a route again if the queue at any narrow edge it priced has changed. Each sector keeps the distances from its cells to its portals. All of this is derived data, neither saved nor hashed. Keeping routes when the grid changes would add little: 18 to 29% of routes had ever been planned before.
- **Structure changes.** A change invalidates the fields in the sectors it touches, and only the groups routed through them replan.

### Land units

- **Local avoidance.** Overlaps are resolved by position, not by steering force. Each overlapping pair moves apart by 0.4 of the overlap per tick. A moving unit closes at most 0.4 of the gap to a neighbour per tick, so it slides past. *Moving units have priority over idle friends*: a still unit gives way by 0.5, to the side, and the mover by 0.1, driving up to 1 m into its footprint. Units holding to fight, and members of a marching block waiting at their station, count as still. Enemies share evenly. In a marching block only, a unit may also close the way a friend in front drives on in the tick; elsewhere this raised the worst overlap. A marching unit whose step its neighbours change takes the mean of that step and its last one; without this, units wedged in the ranks answered each other's last step and swung to and fro every other tick.
- **Rules.** Each unit reads only start-of-tick state and writes only its own row. Land units never enter blocked cells.
- **Search reach.** Queries by footprint reach out by the largest radius in the grid layer this tick, not in the unit table.
- **Overlap.** `Sim::overlap` measures the deepest penetration as a fraction of radius; tests and the benchmark report it (mean 0.098 in the combat benchmark).
- **Stuck units.** A unit moving less than a quarter of its step along its way scores 2, else loses 1. At 40 it replans, or arrives if within 40 m of its slot; at 300 it gives up, unless it is in the ranks of a marching block.
- **Group moves.** Units in one command form a group. Formation slots are spaced at twice the largest member radius plus 4 m (land) or 30 m (air), and the group moves at its slowest member's speed. Land units over 12 m in radius stand in rows of their own in front.
- **Marching.** A land group of 3 or more on an attack-move or patrol of at least 1,200 m marches as a block (`movement/march.rs`). Its *anchor*, a point with no unit, follows the route, and members steer to their *stations* round it: direct fire in front, then anti-air, artillery, and the unarmed, in rows at most 260 m wide.
- **March pace.** Full while 85% of members are within 25 m of their stations, falling to 80% of it at 76% or fewer. A slowest pace of 15% made whole armies crawl. Members over 400 m away do not hold the block back.
- **March end.** In a narrow gap members try half and then 0.15 of their side offset. Once 5% of the members are front units in a fight, the block breaks ranks and everyone closes in. The march also ends within 60 m of the goal, or when the anchor makes no way for 100 ticks. The 1,200 m limit equals the AI's staging distance, so that a final assault closes in at once.
- **Battle lines.** A hull turns at up to 5 rad/s to its way, and at 1.2 rad/s to its target while standing to fight. Front-line units of up to 12 m radius drive to and fro at 2 m/s in 1.5 s steps. Artillery and larger types stand still.
- **Plans.** A group holds its waypoints, the current index, the patrol's loop start, and the tick its first member arrived. It moves on when all members wait, or 50 ticks after the first arrived, with fresh slots and routes. Queued waypoints for some members go to a copy of the group.
- **Guard groups.** Land guards take slots on a ring; aircraft circle. The group re-forms only when its point moves more than 40 m.

### Aircraft

`movement/flight.rs` holds the flight code. There is no grid pathfinding.

- **Fixed wing.** Flies along its heading between the *stall* (half its top speed) and its top speed. The turn rate is at most sideways force over speed, and the roll time limits its change. A turn at the tightest rate bleeds a quarter of the speed. The kept velocity is the aircraft's own even where the map edge stops it.
- **Attack runs.** A fighter leads its target by up to 1.5 s, flies on with the `EXTEND` flag once the target is behind and within a turn radius, and turns back at 1.2 turn radii, at least 200 m. A bomber runs at the stall, and out to its bomb carry plus 40 m, which gives it a straight run to line up. No aircraft runs out within a turn radius of the map edge.
- **Fights on the way.** On an attack-move, patrol, or guard, an armed aircraft takes a target within its own vision radius on scan ticks, picked by its ID among the 8 nearest, so that a group shares its targets out. `Units::fight` holds the target and where the aircraft left its route. The fight ends when the target dies, is lost, or is beyond the *leash*: 15 s of flight at top speed, or 600 m from what it guards. The next target must be within the leash of the same point. A leash of 1.5 km was too short for fighters.
- **Circling.** Fixed-wing aircraft circle their slot at 60% of top speed, at least 300 m out.
- **Hover.** Accelerates in any direction towards the velocity that brakes it onto its slot. On an attack it holds a ring at 0.6 of its weapon's range, orbiting at 6 m/s.
- **Height.** Each type cruises 35 to 90 m above the terrain, looks 4 s ahead, and climbs at up to 25 m/s. Over ground too steep to climb in time it is lifted to a 20 m clearance at once, but keeps at most the climb rate as velocity.
- **Escorts.** A fixed-wing member at least 1.3 times faster than its group circles the mean position of the slow members.
- **Step bound.** At most 16 m per tick for aircraft and 6 m for land units. Projectile sweeps and blasts widen their search by the bound, so a faster type must raise it.
- **Setting down.** A transport with the `LAND` flag descends within 20 m of its slot to hover 3 m up. It snaps on with no velocity, and never "arrives", so it stays in its flight group.

## Combat

- **Unit table.** Tests enforce the design rules on it: combat value per mass (√(health × DPS) / mass) rises about 1.3× at T2 and 1.7× at T3, anti-air cannot hit ground, and artillery and missiles outrange direct fire. [units.md](units.md) lists the values.
- **Target acquisition.** Each armed unit rescans every 5 ticks, offset by its ID, with a nearest-first ring search. It keeps a valid target in range, and breaks ties by entity ID. Units and armed structures come before unarmed ones. A `structures_first` weapon searches structures first.
- **Skipping empty ground.** Owner masks for 256 m blocks and for structure cells let a search skip ground that holds only its own side. Weapons with a range over 2 km rescan every 10 ticks and walk 1,024 m blocks.
- **Weapon kinds.** Direct fire (linear lead, or a lead along the arc against fixed-wing aircraft), ballistic (the low arc, or a fixed `elevation`), homing, bomb, instant hit (optionally a sustained beam), and Lattice's `Slug`. Shells with a blast radius have a proximity fuse against aircraft. Every anti-air shot flies at least twice as fast as the fastest aircraft, which a test checks.
- **Line of fire.** Direct-fire and instant-hit weapons sample the line to the target every 10 m against the heightmap, so narrower ridges can be missed. A search tests at most the 8 nearest candidates. Scan ticks and every shot check again.
- **Projectiles.** Dense storage without handles. Fired in phase 4, created in phase 6, first flown on the next tick, and swept against bounding spheres and the heightmap. An order-keeping compaction removes finished rows.
- **Instant hits.** Resolved in phase 4 by a ray through the grid and the heightmap.
- **Orders.** An attack group re-aims every 10 ticks when its target has moved more than 40 m.
- **Shot sources.** Each damage event carries its shooter and the point it fired from. The victim's player may know the point; the shooter's identity is used only through that side's intel.
- **Guard checks.** Every 10 ticks a guard group searches for the nearest detected enemy round what it guards. Phase 6 records hits on guarded entities.
- **Return fire.** Phase 6 groups surviving idle victims by owner, shooter, and layer, and orders them to attack-move to the shot's point, with a deadline. Phase 2 turns that into an attack once the owner detects the shooter.
- **Shields.** Hit tests check enemy shield spheres before units and terrain. A shot fired from inside passes out, unless an aircraft fired it. A shield hit absorbs the whole shot with no blast. A shield at zero drops, and returns at half its pool after a delay. Without energy it stays down.
- **Personal shields.** The shield is the unit's own bounding sphere. A shot on a unit whose shield was up at the tick's start has no blast, and phase 6 takes its damage from the pool. Unlike a generator's, the hit carries a damage event, so the unit answers it. Crash blasts skip it.
- **Cost.** The 16,000-unit combat benchmark (`cargo run --release -p sim --example bench`) ticks in about 9 ms, movement and marching included.

## Economy and building

- **Economy phase.** Adds income, sums each player's demand, computes efficiency per resource as min(1, (stored + income) / demand), and drains every consumer at the lower efficiency.
- **Structures.** A site exists from placement with partial health and blocks the navigation grid. `Sim::check_site` validates footprint, deposit, and cap for both commands and the UI ghost.
- **Tier 4 sites.** A tier 4 unit is built from a structure of kind `Assembly`. Phase 7 reserves a unit-cap place for a finished site before the factories get theirs, and phase 6 swaps the site for the unit. Without a place the site stays, and `Cancel` refunds it. To add a type, add it to its faction's unit table with tier `EXPERIMENTAL_TIER`, one `assembly(...)` line to the structure table, and its icon and model.
- **Engineers.** Each holds one job (build, repair, reclaim, area reclaim, or patrol reclaim) and walks into range first. Co-building rates add.
- **Factories.** A factory group owns one queue; each idle member takes the next item its tier allows. Exit points are spread.
- **Maps.** `generate_skirmish_map` places deposits and landforms (`landforms.rs`) once per player, turned about the middle of the map. Landforms keep out of lanes 340 m wide between the bases and 750 m clear of each start. `cargo run --release -p sim --example map_view -- --seeds 1-24` checks that every start and deposit is joined, and draws pictures with `--out DIR`. `generate_test_map` is for tests and benchmarks.
- **Commander.** Supplies the base income and storage, which stop when it dies.
- **Cost.** `bench -- --economy` ticks in about 11 ms.

## Wrecks

Dense storage with no per-tick update. Each wreck holds a mass that engineers drain. Wrecks block neither movement nor fire. Reclaim searches read a grid of 128 m cells, derived data that the first search after a load rebuilds; ties go to the lower entity ID.

- **Falls.** Phase 6 works out an aircraft's whole fall when it dies: 70–100% of its horizontal speed, with random drift, lift, and yaw. The stored fall is hashed and saved, and the client draws the hull from the same numbers. The wreck appears in the landing tick. An aircraft less than 1 m up leaves its wreck at once.
- **Crash blasts.** The landing queues a `Crash` event for each unit in the blast, of every owner. It is a kind of its own because it has no shooter, so return fire and guards never see it. Structures, shields, and wrecks are left alone.

## Transports

- **Carrying.** Boarding parks the unit's slot. Its ID, handle, type, and health go into `Sim::transports`. Setting it down gives a new row under the old handle and ID. Carried units still count toward the unit cap.
- **Capacity.** 8 slots. A land unit takes 1 up to 5 m radius, 2 up to 8 m, and 4 up to 10 m. Larger units, the commander, and aircraft cannot board.
- **Jobs.** Up to 16 per transport: load a group, unload at a point, or ferry. The transport flies to each in a group of its own; if it leaves that group its jobs end and its cargo stays.
- **Boarding.** Phase 2 lists the units within 50 m, nearest ID first, while they fit; phase 6 parks them. A load ends when the transport is full, its group is gone, or 30 s pass with no boarding. A ferry leaves once full, or 5 s after the last unit boarded.
- **Unloading.** Every passenger is set down in one tick, on a cell in the same navigation component as the point.
- **Ferry rally.** A factory whose rally point is within 50 m of an own ferry's pick-up point sends its units to that ferry.
- **Loss.** Passengers die with the transport; in the air each gets a fall of its own.

## Intel

- **Grids.** Each player has a grid of 40 m cells with two flags, vision and radar. It is rebuilt every 5 ticks from stencils of row runs, so intel is accurate to about 28 m.
- **Targeting.** Reads the attacker's owner's grid. Direct-fire, instant-hit, and bomb weapons need vision; artillery and homing weapons accept radar, with 3× spread. A weapon checks again as it fires.
- **Ghosts.** Remembered enemy structures are hashed game state.
- **View API.** `Sim::view_for(player)` returns copies only: own entities, enemies in vision, blips with a position and key only, ghosts, and wrecks in vision. An own unit's order on an unseen target shows its blip key. A property test checks that nothing hidden leaks. The client and the AI read the game through this view.
- **Blip keys.** The counter-based hash of match seed, viewer, and entity ID, so a key stays the same while the entity lives. It is opaque, not secret.
- **Radar upkeep.** All or nothing. A dark radar restarts once storage holds 5 s of its upkeep.
- **Fog.** A layer over the terrain from a two-channel mask, blurred on the CPU after each rebuild and filtered again in the shader into soft edges about 40 m wide.
- **Client.** Through a player's eyes, the debug HUD counts only what that player may know, and selected units that leave the view leave the selection.

## Defeat

When a player's last commander dies, phase 6 marks it defeated. Each entity's destruction tick is the defeat tick plus a delay plus a random offset keyed by seed, defeat tick, and ID, so it is not stored. A defeated player's commands are ignored. If at most one player still stands at the end of phase 6, the match is over; players that fall in the same tick draw.

## AI

Every 5 ticks, staggered by player number, each AI player receives an immutable `Snapshot`: a copy of `Sim::view_for(player)` plus public map data. The decision function takes only the snapshot, never `&Sim`, and keeps no state between thinks. Its commands are stamped for a future tick, by the difficulty's reaction delay, and enter the command log. Resource multipliers apply inside the simulation, and are hashed.

The driver waits for a pending result before the tick it is stamped for and before that player's next snapshot, so a match is a pure function of seed, setup, and human commands, whatever the thread timing.

- **Layers.** The strategic layer plans economy, factories, upgrades, and tier 4 sites. The operational layer forms armies, picks objectives, and gives orders. Fighting is left to the units' own behaviour.
- **Judgement.** `brain/judge.rs` measures a force as the square root of its health times its damage per second against land units. Blips count as the mean enemy land unit in vision. `brain/assault.rs` compares the units at the staging point with the enemies within 700 m of the objective: a gathered army goes at 1.1 times their strength, any army at the 3-minute window at 0.7 times, and 150 units at any odds.
- **Withdrawal.** `Brain::withdraw` judges each fight per 400 m cell, and gives its units a plain move back when the enemies within 600 m have more than 1.6 times the strength of the friends within 500 m. A unit on a plain move is not judged again. Brood's strike on Lattice skips both checks.
- **Transports.** Run with load and unload orders. Each think reads what a transport is doing from its jobs, its cargo, and the `board` of waiting units.
- **Tests.** Read hand-made snapshots (`brain/scene.rs`).
- **Cost.** 30 to 121 µs per decision in an 8-player match on a 20 km map (`cargo run --release -p ai --example ai_match -- --players 8 --km 20 --minutes 120`).

## Factions

`Sim` holds one `sim::Faction` per player, set with `Sim::set_factions` before the first tick. It is hashed and saved, and every player can see it. [factions.md](factions.md) has the rules.

- **Types.** `Faction::has_unit` and `Faction::has_structure` decide what a player may build; commands for other types are ignored.
- **Tables.** Joined at compile time in the order Bastion, Brood, Lattice, so a type added to one moves the IDs of those after it. Each file's `FIRST` gives its first ID, and IDs are written relative to it.
- **Mechanics.** `bastion.rs`, `brood.rs`, and `lattice.rs` share a set of hooks: `State` with its hash and save codec, `validate` on load, `unit_logic` in phase 2, `resolve` in phase 6, `income` in phase 7, and `BALANCE`, the constants the balance fingerprint covers. `resolve` returns whether it removed rows, so that references to them are dropped.
- **Types with no builder.** A fused type is not `buildable`, and neither is the commander. A test checks that every tier 4 type comes from a site or from fusing.
- **Persist tags.** `SetGridFocus` 31, `Fuse` 34, `SetAutoFuse` 35, and `March` 40.

### Bastion

- **Power grid.** `Sim::run_power_grid` runs in phase 7 after the economy, on the mass and energy left over once spending is paid and the stores are full, so it cannot stall the economy; a test checks this tick by tick. Reloads count whole ticks, so each player has one carry, and all its reloading guns skip a tick when it fills.

### Brood

- **Fusing.** A fusing set is a move group with its `fuse` flag set, plus a `Fusion` in `brood.rs`. Leaving the group for any reason ends the fusion, so no other order needs to know about it. `resolve` removes the members without a wreck or a death, and `merged` counts them.
- **Fusing in bulk.** Members with a clear straight line to their slot get the `DIRECT` flag and need no route. `bench -- --fuse [N]` measures it.
- **Auto-fuse and eating.** Each nest looks round its rally point every 20 ticks, and each eater searches the wreck grid every 10.

### Lattice

- **Rail network.** `lattice/net.rs` holds one graph per player, derived from the finished structures and the terrain, so neither saved nor hashed. Links are at most 200 m, checked every 5 m, and need a strip 6 m wide clear of every structure but junctions. `Obstacles` answers that for the simulation, the route search, and the AI. An unfinished rail structure blocks nothing.
- **Track routes.** `lattice/route.rs` runs A* over points 60 m apart, where a junction costs as much as 100 m of track, and expands at most 1,000 points. `Sim::on_track` keeps the player's other buildings off their track.
- **Riding.** `lattice/ride.rs` turns a move order into a *trip* when rail takes at most 0.8 of the walking time. Riders are parked, as passengers are. Trips are hashed and saved. `March` is a move that never rides.
- **Railway gun.** `lattice/gun.rs` drives the guns outside the move groups. A `Slug` damages every enemy within 12 m of its line in phase 4, up to the first enemy shield or terrain.

### Faction AI and client

- **AI.** `brain::think` calls `plan` in `brain/bastion.rs`, `brain/brood.rs`, or `brain/lattice.rs`, which share the army layer. Lattice moves two of its settings: `Brain::rally` and `Brain::wave`. `Brain::strike` (`brain/raid.rs`) turns the shared waves off for Brood against Bastion and Lattice, and for Lattice against Bastion. `Brain::lane` is the number of cells kept clear round a new structure: 3 for Bastion and Lattice, and 0 for Brood. Without lanes whole factories were shut in.
- **Client.** `faction_panel.rs` adds each faction's controls to the build menu and factory panel. The power grid's button is in the top bar. Every type has its own model; `icons::stand_in` names the Bastion type whose icon it shares.
- **Options.** `--factions bastion,brood` sets the factions from player 1 on; the last name repeats.

## Balance measurement

Tests check behaviour; a tool measures balance.

- **Test cache.** `test_cache::once` keys a pass on a hash of the running test binary and records it in `target/test-cache/`. Failures are never recorded. `STRATOS_TEST_CACHE=off` runs everything, as CI does.
- **Match tests.** Checks on normal against normal share one match. Tests that tick matches use `tick_unhashed` inside a one-thread `rayon` pool: on a busy machine the global pool was up to 40 times slower.
- **Sweeps.** `cargo run --release -p ai --example balance -- sweep --seeds 1-24` runs one match per core. `--out DIR` writes a series per player and each match's final hash in `results.csv`. The `finish` column says what ended a two-player match: the winner's armed land units or aircraft, whichever have more mass within 900 m of the fallen commander, or fire from afar. `--both` plays each seed in both orders; use it for a mixed pairing.
- **Early verdict.** `--verdict`, for two factions, stops once the pairing is shown to lie outside 45 to 55%, with at most 5% error on each side. The share it stops at overstates the imbalance, so quote a win share only from a sweep without it.
- **Stall rule.** `--stop-stalls` stops a match when, in the last 30 minutes before the horizon, the larger army is less than twice the smaller and no base is threatened. It was fitted on seeds 1 to 24 and checked on 12 more. It is off by default, because bomber raids can end a match from an even position: it stopped 111 of 320 matches that go on to end. Never compare a sweep that uses it with one that does not.
- **Collapse forecast.** `--forecast` counts a match as ended 12 minutes after one army has been 3 times the other for 5 minutes. It is sometimes wrong, so it is not the default.
- **Precision.** 32 seeds in both orders give a standard error of 7 to 8 points, too few to choose by: one setting won 46% on seeds 1 to 16 and 36% on seeds 17 to 128. To tune, fit a logistic model of the win chance to every trial, and test the chosen setting on unused seeds.
- **Several machines.** `tools/match_speed/spread.py` splits a sweep over machines reached by `ssh` and joins the results in queue order.
- **Marches.** A sweep ends with a line on how land units moved, from `ai::balance::march`: the shares *stuck*, *alone*, and *stranded*. Units that fought, or that wait at their station, are counted apart.
- **Set-piece fights.** `balance -- scenarios` runs short fights on a flat map with no economy. `tests/scenarios.rs` checks that each tier beats an equal mass of those below, and that a massed wave trades at least 1.3 times as well as a strung-out one, on the mean of 16 starts; one start is too few.
- **Mirror bias.** `Brain::offsets` mirrors the search for building sites by the direction to the enemy. Without it, one start won 13 of 15 mirror matches.
- **Speed.** Against `c4a47cf`, on the old maps and AI, a match took 0.543 of the CPU time with the same result (1.84 times the work per core), and 768 matches took 179 s on three machines against 804 s for the old code on one. On the new game, 96 matches took 0.69 times as much match time. Cost grows nearly in line with the number of units, and no phase holds enough to give a large gain alone.
- **Rejected.** Putting still units to sleep saves at most a fifth. Random early stopping with a forecast saves 1.05 to 1.25 times. Stopping every match and averaging the forecasts misses the win share by up to 48 points. No measure at 30 to 60 minutes tells which matches will end.

## Spectator demo

`crates/client/src/demo.rs` is a script of its own, apart from the AI. It reads the whole state, keeps none, and thinks every 10 ticks. Its build order follows the economy and not a timetable, so balance changes do not break it: generators and extractors come first in a stall, and factories, turrets, shields, and guns start only with slack. It keeps 30 m lanes clear round structures; 20 m boxed engineers in. It starts at tick 21,000, 35 minutes in.

## Save and load

A save is the full state in a binary file, with its hash. The command log continues from the saved tick, so a replay can start from a save.

- **Format.** Hand-written, little-endian, with fixed-width fields and no serialisation crate. A file starts with a magic, a format version (saves are at 14), and a balance fingerprint, and ends with a checksum. The fingerprint hashes the type tables and the balance constants, so a file written with other balance data is refused. It does not cover code changes. A map is stored as a recipe, not as heights. A client section is stored but neither read nor hashed.
- **Loading.** Validates everything before use, rebuilds the derived grids, and compares the hash. A file crafted with a matching hash must not make loading or the ticks after it panic, so any new saved field needs validation; a test mutates 3,000 saves and 600 replays. Lengths are checked before anything is allocated.
- **AI.** The driver is flushed before a save. The AI keeps no state, so a new driver continues exactly.
- **Replays.** A starting save, the low 32 bits of every tick's hash, the final hash, and the full command log. Playback runs no AI and no demo script, reports the first divergent tick, and keeps a snapshot every 600 ticks for seeking back. The client records each match in `replays/` and keeps the newest 50; `--record PATH` names one file instead.
- **Sizes.** At 16,000 units a save is about 3 MB and loads in about 340 ms. Replays take 6 to 8 KB per game-minute.
- **Cross-architecture check.** `replay-check` replays files headlessly. CI records on x86-64 Linux and checks on x86-64 Linux, ARM Linux, and ARM macOS.

## Graphics

### Models

- **Shapes.** Built in Rust code, so the repository holds no binary model files. *Prisms* have hard edges, *hulls* join rings with flat faces (Brood's cells), and *lofts* are smooth skins over rings. Models are in metres, nose along +x. Each type has a body and an optional turret.
- **Limits.** Units stay under 2,000 vertices and structures under 3,000; experimentals and the new factions' factories may take 6,000.
- **Textures.** Generated at start-up into two arrays of 256 × 256 layers, one layer per surface: albedo with the team mask in alpha, and normals.
- **Material.** A WESL extension of `StandardMaterial` tints masked texels and adds glow, so there is one material per player.
- **Moving parts.** A *rig* (`models/rig.rs`) lists up to 24 joints, each a wheel, track, or leg. Every vertex names its joint, and the vertex shader moves it. The body instance carries its motion in its unused turret fields, so an instance stays 64 bytes. Low-detail meshes, wrecks, sites, and structures do not move.
- **Detail levels.** Beyond 600 m a unit draws the 12 parts that show most, or 18 for a large model; it switches back nearer than 520 m.
- **Occlusion.** `occlusion.rs` casts 32 rays per vertex. The result goes in the fraction of the second UV channel's x, whose whole part is the texture layer.
- **Structures.** Stand on a plinth at the highest ground under them, with a foundation where the ground falls away.
- **Wrecks.** The unit's own model with a scorched material.
- **Samples.** `client dev view --scene gallery-factions`, `gallery-units`, `gallery-structures` (with `--faction NAME`), and `gallery-effects`. `client dev export-samples DIR` writes the meshes as JSON.

### Drawing

- **Instancing.** After each tick every visible unit becomes one 64-byte instance in a list per mesh. Each frame the instances that meet the frustum are copied into the uploaded batches. Batches are drawn in the transparent phase, opaque and with depth writes, before every truly transparent item. Without culling, instancing was slower than one entity per unit.
- **Pass order.** Units stay in a render pass after the terrain's; sharing its pass took 9.6 ms a frame against 8.3 ms.
- **Lines.** Tracers, trails, beams, health bars, and aircraft lines are 64-byte line instances, not gizmos. They are not culled.
- **Turrets.** Turn at 2.5 rad/s. A unit's turret is an instance; a structure's is a child entity.
- **Aircraft attitude.** Bank and pitch come from speed, turn rate, climb, and acceleration in the tick window, packed into 4 bytes.
- **Rail.** `client/src/rail.rs` lays links with 10 m or 2.5 m pieces, again only when the network changes. Beyond 2,500 m lines and icons stand for all of it. `--focus rail` starts over the longest train.
- **Pipeline warm-up.** Bevy compiles a pipeline on its first draw, which stalls the frame. At start-up the client draws every registered mesh and material pair out of sight. A module that adds a new pair must register it with `WarmUp::add` during `Startup`.

### Light and effects

- **One lighting path.** `client/src/lighting/` lights terrain, instanced units, and entities alike. A new lit material must call `light_surface` in `lighting.wesl`, or it stands out. It serves the one sun only; a point light would need its own code.
- **Own versions of Bevy's effects.** Each gives a like picture for less time: the shading loop (0.6 ms), the shadow sampling (1.4 ms), `EnvironmentMapLight` (4 ms), and bloom (0.9 ms).
- **Sun shadows.** Bevy's cascaded maps, 2 cascades of 2,048 texels, spread by `fit_cascades`. Each batch also holds its casters, sorted by cascade.
- **Baked light.** `bake.rs` works out terrain shadow height, sky share, valley fog, and ground height for each terrain vertex. The terrain casts nothing into the shadow maps. Soft particles and contact patches use the baked ground.
- **Clouds, fog, and haze.** Cloud noise tiles over the client's hour-long clock. Haze starts beyond the point the camera looks at.
- **Marks of battle.** `fx/field.rs` holds track marks, dust, burning wrecks, and smoke columns, each with a pool of its own and a cap per tick.
- **Recoil.** Found by comparing reload counters between ticks, and carried in the turret instance's `scale`. Walkers do not rock, because their feet would leave the ground.
- **Tone mapping.** TonyMcMapface. Khronos PBR Neutral crushed the blacks. Line shaders raise their colours 1.6× to come out as authored.
- **Comparing.** `--without LIST`, on the `dev` commands, turns effects off by name (`Effect::NAMES`).

### Measuring

- **Frame cost.** The paused battle (`client dev bench 300 --scene battle`) has a median of about 7.4 ms with every effect and 5.3 ms with none. The GPU is the limit with effects on. Shadows cost 1.6 ms and bloom 0.9 ms.
- **`client dev bench N`.** Reports mean, median, p10, p95, and worst frame time with the simulation paused, or running with `--live`. The p10 varies least on a busy machine. `--flip-zoom` fails if a pipeline compiles on a zoom switch.
- **Traces.** `tools/trace_summary.py` and `tools/trace_worst.py` read a Chrome trace (`--features trace`), and `tools/samply_summary.py` a `samply` profile.
- **Repeatable pictures.** `client dev shot` advances the clock by a sixtieth of a second a frame, so the same options give the same pixels.
- **Scene cache.** Offscreen runs save the fast-forwarded scene in `target/release/scene-cache/`, keyed by a hash of the simulation, AI, and scene sources.

## Sound

- **Approach.** `cpal` opens the device, and a mixer of our own fills its buffers. Bevy's audio would have changed the feature hash of every Bevy crate. Messages reach the mixer over a channel.
- **Synthesis.** All 20 cues are made in code at start-up, so there are no audio files. Tests check that synthesis is deterministic and within bounds.
- **Mixer.** At most 24 voices; a louder sound replaces the quietest. Equal-power panning and a soft limiter.
- **Triggers.** Found in the tick window from new projectiles, beams, impacts, wrecks, and falls in shield pools. Orders, notices, and alerts come from the messages of `feedback.rs`. Any system can send a `SoundEvent`. Only what the viewpoint sees is heard, plus the player's own shots.
- **Limits.** Each cue has a reach and a cool-down. At most 5 combat sounds start per frame, or 2 at strategic zoom.
- **Offscreen and tests.** `shot`, `bench`, and tests use a null sink and open no device. `--no-audio` mixes nothing.

## Terrain and camera

- **Heightmap.** `u16` heights at 10 m spacing, in steps of 1/64 m, which convert to metres exactly. A 40 km map is 32 MB.
- **Coordinates.** z is up. Headings are radians, counter-clockwise from +x.
- **Rendering.** Chunked quadtree level of detail, so the full map fits on screen.
- **Strategic zoom.** Past a set distance, units and structures become screen-space icons 16 logical pixels tall, built in `client/src/icons.rs` and coloured per player.

## Controls and feedback

[controls.md](controls.md) lists every key binding.

- **Input.** Clicks and orders are in `select.rs`, the interface in `ui.rs`, and other keys in `controls.rs`. Control groups and bookmarks are client state, not saved.
- **Messages.** Each order writes an `OrderEvent`; notices and alerts write `NoticeEvent` and `AlertEvent`.
- **Notices and alerts.** The simulation gives no events for these, so the client compares the player's own entities with the last tick it saw. Alerts of one kind come at most once per 8 s of game time.
- **Drawing.** Order markers and range rings read only the frame snapshot; job queues, transport jobs, and structure rings read the game and are held gizmos. Close range rings share one, and at most 48 are drawn.
- **Build streams.** Engineers show their link to their job as glow particles, for the 48 nearest the camera.
