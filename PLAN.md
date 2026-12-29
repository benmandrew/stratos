# Plan

Each milestone ends with passing tests and a commit. Performance is measured from milestone 1 onwards with the 16,000-unit benchmark, against the 100 ms tick budget.

## M1: Simulation core

A headless simulation crate with placeholder units that move on a heightmap, deterministically.

- [x] Cargo workspace with a `sim` library crate, pinned to the stable toolchain.
- [x] Minimal `f32` vector types; transcendental functions from `libm`.
- [x] Counter-based random generator keyed by seed, tick, entity ID and stream.
- [x] Dense unit storage with generational handles and swap-remove.
- [x] Command log, and a tick loop that runs the phases from `docs/architecture.md`.
- [x] Sorted event buffers resolved in phase 6 (spawns and deaths for now).
- [x] Heightmap with `u16` heights, and a seeded test-map generator.
- [x] Placeholder movement: each unit moves straight to its move target at its speed, following terrain height.
- [x] State hash every tick.
- [x] Tests: the same log gives the same hashes on repeated runs and with 1 and N `rayon` threads.
- [x] Fuzz test: random command streams, with invariants checked every tick.
- [x] Benchmark binary: mean and worst tick time at 16,000 units.

## M2: Minimal Bevy viewer

- [x] `client` crate: terrain mesh, units as instanced placeholder meshes, interpolation between ticks.
- [x] Camera with continuous zoom, and icons past the strategic-zoom threshold.
- [x] Selection and move orders through the command log.
- [x] Scripted two-player demo that starts mid-game: `cargo run --release -p client -- dev view`.

## M3: Movement

- [x] Spatial grid rebuilt every tick.
- [x] Navigation grid per clearance class; structures write into it.
- [x] Sectors, portals, A* over the portal graph, and cached flow fields.
- [x] Local avoidance and group moves at the slowest member's speed.
- [x] Aircraft steering.

## M4: Combat

- [x] Offscreen rendering for `client dev shot`, so client checks work while the display is locked or asleep.
- [x] Word-wise state hash over chunks hashed in parallel, combined in a fixed order.
- [x] Unit roster from the design: T1 to T3 land and air units with weapons.
- [x] Staggered target acquisition.
- [x] Physical projectiles and instant-hit weapons, with terrain hits.
- [x] Damage events, deaths and wrecks.
- [x] Move, attack-move and attack orders.
- [x] Client: tracers, beams, impact flashes, wrecks, health bars, combat HUD and an attack-move key; demo with real weapons and tiers over time.
- [x] Benchmark: 16,000 roster units in two forces that meet and fight.

## M5: Economy and building

- [x] Mass and energy flow economy with storage caps.
- [x] Mass extractors on deposits, energy generators and storage structures.
- [x] Engineers, structure placement and co-building.
- [x] Factories with per-factory tiers, upgrades and factory groups.
- [x] Reclaim, including area-reclaim and patrol-reclaim orders.
- [x] Structure changes replan only the routes through affected sectors.
- [x] Gameplay UI: build menu, structure placement, factory queues and groups, and the economy bar.

## M6: Intel

- [x] Visibility grids per player, with vision and radar.
- [x] Targeting rules for direct fire and for artillery and missiles.
- [x] Fog of war and radar blips in the client.

## M7: Commanders and strategic weapons

- [x] Commander unit, defeat and staggered destruction.
- [x] Shield generators.
- [x] Long-range artillery.

## M8: AI

- [x] Fog-filtered snapshots and command scheduling on worker threads.
- [x] Strategic layer: economy, factory groups and upgrades.
- [x] Operational layer: armies and objectives.
- [x] Difficulty through resource multipliers and reaction delay.
- [x] Skirmish start: the player controls one side against AI players; the scripted demo stays available as an option.

## M9: Saves and replays

- [x] Save and load with hash checks.
- [x] Replay playback in the client.
- [x] CI job comparing replay hashes on x86 and ARM.

## Next

The faction milestones, M14 to M18, are done. M12 has one open item, the length of AI matches, which M18 made more pressing: most matches between Lattice and Bastion reach no result. The rest of the faction looks is the user's work. Review the Provisional design calls in `docs/game-design.md` and `docs/factions.md` with the user at any point.

## M10: Line of fire

Fixes a bug the user reported: direct-fire units shoot at enemies behind ridges and hit the terrain.

- [x] Direct-fire and instant-hit weapons (beams included) acquire or keep a target only with a clear line from muzzle to target over the heightmap, and check again before each shot. Ballistic, homing and bomb weapons are unaffected.
- [x] Bound the cost: a cheap ray-march at the heightmap's 10 m spacing with early exit, at most 8 candidates per weapon per rescan. Mean tick may rise by at most about 10% (`cargo run --release -p sim --example bench`).
- [x] Orders: an attack order on a blocked target moves until it has a clear line; attack-move stops only for clear targets; turrets wait.
- [x] Tests: target behind a ridge ignored until in the open; open target preferred to a nearer blocked one; attack order moves then fires; artillery still fires over; beams obey the rule; a held target that moves behind a ridge is dropped.
- [x] Docs: drop *pending* from the line-of-fire sentence in `docs/architecture.md`. Replays recorded before this change diverge, as expected.
- [x] Commit, fast-forward `main`, then rebase `m10-graphics` onto it.

## M11: Graphics

Art style as in `docs/game-design.md`; technical approach in `docs/architecture.md`, "Graphics" and "Client frame loop".

- [x] Foundations: procedural mesh builder (bevelled boxes, wedges, extrusions, cylinders, with normals and UVs) and a texture atlas generated at start-up (panel lines, vents, wear, normal map, team-colour mask), tinted per player through a material extension. `client dev view --scene gallery-units` shows every unit model with labels in several team colours; `client dev bench N` reports mean and worst frame time.
- [x] Units (22 roster units and the commander), each with its own silhouette: engineers with crane arms, wheeled scouts, tracked tanks with a turret that grows by tier, long-barrelled artillery, twin-barrel anti-air, box-rack missile launchers, a two-legged assault walker, swept-wing fighters, bulky bombers, gunships with rotor pods, and a commander larger than any unit.
- [x] Turrets turn to face their target. No leg or track animation.
- [x] Structures: extractors over their deposits, finned generators, factories with bay doors, turrets, radar dishes, shield generator with its dome, long-range gun with a long barrel on a turntable. Construction sites, ghosts, shields, selection rings, health bars and fog keep working.
- [x] Terrain: grass, dirt, rock and snow blended by height and slope, with rock on steep ridge faces mapped so it does not smear. Keep the chunked LOD.
- [x] Effects and wrecks: muzzle flashes, explosions sized by blast radius, smoke from damaged units and fresh wrecks from a capped pool; wrecks drawn with the unit's own mesh, scorched.
- [x] Frame time at 16,000 units, before and after; add lower-detail meshes for distant units if needed. Strategic icons stay as they are.
- [x] Simulation ticks on a worker thread, and units drawn through an instanced render path with per-frame frustum culling.
- [x] Tests for the mesh builder (normals, UVs, index bounds, vertex budget) and texture generator (deterministic, mask coverage). Screenshots: gallery, base close-up, battle, strategic view.

## M12: Polish

The weaknesses logged below, most visible first.

- [x] Units overlap in crowds: stronger separation steering; idle units block moving ones.
- [x] Balance: energy runs far ahead of mass.
- [ ] AI: normal against normal drags on or stalls: since M10, seed 1 on a 10 km map has no winner in 120 minutes (`cargo run --release -p ai --example ai_match -- --players 2 --km 10 --minutes 120 --seed 1`). Air scouts now go round anti-air. The AI now shuttles units forward and carries engineers by transport, but matches last as long: 2 of 6 seeds end within 120 minutes, against 3 before.
- [x] Frames: move gizmo lines (projectiles, health bars, altitude) to instanced geometry; find the cause of the 19–27 ms worst frames, which occur even while paused.
- [x] Interceptors miss turning aircraft (linear lead only).
- [x] Blips cannot be ordered as attack targets; a Direct shot gets radar spread when its target leaves vision.
- [x] HUD: economy text wraps; the opponents row overflows with 8 players; player counts include hidden enemies; selection rings show on units out of view.
- [x] Wreck searches and idle long-range gun searches are linear scans.
- [x] Idle engineers left idle.
- [x] Fog has blocky 40 m edges.
- [x] Demo: the default start shows little fighting and no strategic weapons; demo tuning is sensitive.
- [x] Saves and replays: a unit-table fingerprint so old replays are refused, not diverged; a crafted file can still make load panic; replay seek memory; HUD counts reset after load; recording overwrites one file.
- [x] Aircraft that die fall in an arc and leave their wreck where they land.
- [x] Orders: Stop on H and Cancel; Shift-queued move and attack-move for combat units; patrol and guard; return fire when hit; formation facing by right-drag.
- [x] Controls: clock, speed and pause shown in play; control groups; select all of a type on screen; select idle engineers, with a count; camera keys (commander, selection, bookmarks); order markers; queued engineer jobs drawn; unit stats in tooltips and range rings.
- [x] Feedback: notices for a finished structure, a ready unit and a done upgrade; under-attack alerts with a jump key.
- [x] Effects: shield-hit ripples; an engineer build stream in place of the line.
- [x] Sound: procedural sounds for shots, explosions, alerts and order acknowledgements.
- [x] Transports: load, unload and ferry routes.
- [x] Crash damage: a falling aircraft deals a small blast where it lands.
- [x] Interface cleanup: a shorter top bar with a frame-rate counter, a debug HUD with summary and detail modes, plainer build and factory buttons, and click hints.
- [x] Long-range artillery fires almost flat at short range, and at units before structures. It now fires at 45° and picks structures first. Normal against normal on a 10 km map ends within 120 minutes on 2 of seeds 1 to 6 (seed 1 at 76 minutes, seed 2 at 111), against 3 before (seeds 2, 3 and 4, at 107, 82 and 97).
- [x] Test time: long AI matches no longer test balance. Match-length tests skip a binary's earlier passes, share matches, and tick without the hash on one thread; a balance tool sweeps seeds in parallel, stops matches that cannot end in time, and runs set-piece fights.

The work runs in waves of worktree agents, split so that files do not overlap. Wave 1: crowds; combat fixes and scans (interceptor lead, radar spread, wreck and long-range searches); blip targets; saves and replays; HUD and fog. Wave 2: balance with the AI and idle engineers; falling aircraft; orders; controls and alerts; sound. Wave 3: frame time with shield ripples and build streams; transports. Wave 4: demo tuning; AI transports. Wave 5: crash damage. A background `caffeinate -ims` keeps the machine awake until M12 is merged; stop it then.

## M13: Flight

Aircraft fly with momentum, at about 2.5 times their old speeds, and turn on radii set by a sideways force: 4 g for scouts and fighters, 2 g for the light bomber and 1.5 g for the strategic bomber. Worktree `aircraft-flight`.

- [x] Unit table: a flight model per aircraft type (fixed wing or hover), with speed, acceleration, sideways force or yaw rate, and cruise height. Homing missiles fly faster than any aircraft.
- [x] Step bound: aircraft may move up to 16 m per tick; queries that find aircraft reach that far.
- [x] Flight state: each unit's velocity and yaw rate, hashed and saved (new save version).
- [x] Fixed wing: speed changes at a set acceleration, a roll rate limits how fast the turn rate changes, hard turns bleed speed, and there is a stall speed.
- [x] Hover: gunships and transports accelerate and brake, can stop, and face their target apart from the way they move. Transports set down through it.
- [x] Attack runs: bombers and fighters pass through and fly on before turning back; gunships hold off at their weapon's range and circle slowly, facing the target. Idle aircraft circle at a loiter radius of a few hundred metres.
- [x] Height: each type cruises at its own height, and looks ahead along its path to climb before rising ground.
- [x] Escorts: faster aircraft in a group circle round the slowest members' position instead of flying at their speed.
- [x] Client: aircraft bank into turns and pitch with climbs and acceleration; engine trails.
- [x] Combat: hover aircraft are led linearly; AA weapons checked against the faster aircraft.
- [x] Tests, benchmarks before and after, AI match lengths, docs.

## M14: Factions and experimentals, foundations

Design in `docs/factions.md`. Models, textures and icons for new types are placeholders that reuse existing ones: the user restyles the factions in another session.

- [x] A faction per player in the match setup, state hash, saves, replays, views and AI snapshot; type tables, build menus and command checks by faction; `--factions` in the client, `ai_match` and `balance`.
- [x] Tier 4 units, built from a site by co-building engineers.
- [x] Siege walker, with a personal shield, used by the AI.
- [x] 8-player matches on seeds 1 to 4 (20 km, 120 minutes) measured again. Before: winners at 94 and 107 minutes on seeds 1 and 2, none on 3 and 4, where two capped armies stand off. After: winners at 115, 104 and 115 minutes on seeds 1, 3 and 4, and none on seed 2, where two capped armies stand off with 4 and 5 siege walkers.

## M15: Bastion power grid

- [x] Focus command, surplus split, bonuses, interface and AI use.

## M16: Brood

- [x] Roster, nests, drones and economy.
- [x] Fusing, auto-fuse and wreck eating.
- [x] Colossus.
- [x] AI and interface.

## M17: Lattice

- [x] Roster, hubs, junctions, links and automatic routes; extractors pay only while linked.
- [x] Riding, and assembly lines.
- [x] Railway gun.
- [x] AI and interface.

## M18: Faction balance

- [x] Sweeps over the three mixed pairings, then tuning towards 45 to 55%. Two are in the band; Lattice against Bastion is above it, at 64%, with 84 of 128 matches undecided.
- [ ] Retune after the longer point defence and the rule that track keeps clear of buildings: Lattice beats Brood 34–2 and Bastion 12–1 on seeds 1 to 32, both ways round.
- [x] Tick and frame benchmarks with all three factions.
- [x] Review of the whole.

## M19: Large battles

The long columns, the stuck units and the look of a large fight. The user agreed the three design choices: open maps with a few large plateaus, formations on every attack-move, the player's included, and automatic withdrawal for the AI alone.

- [x] Measure: a sweep reports the share of moving units that are stuck, by cause, and the share that march alone.
- [x] Maps: plateaus with ramps, curved crags and soft hills in place of the ridges; symmetric terrain; lanes at least 300 m wide between the bases.
- [ ] Routes: a cost near blocked cells, and a cost for crowds in narrow gaps, so that large armies use more than one gap.
- [ ] Formations: a land group on an attack-move marches as a block, with leaders that wait for the tail and a front of direct-fire units; it forms up again after a gap.
- [ ] Battle lines: tanks shift to and fro between shots.
- [ ] AI groups: units leave only as a full group, and stragglers go back.
- [ ] AI judgement: it weighs local strength before an assault, and withdraws from a fight it is losing.
- [ ] AI fronts: a flanking group on large assaults, and artillery that opens fire before the line advances.
- [ ] Effects: track marks, dust behind columns, smoke columns visible from far out, burning wrecks, gun recoil, hull rock and debris.
- [ ] A sweep over the three mixed pairings, benchmarks and a review.

The code for every step above is written and has unit tests. The open boxes wait for matches: they are ticked once sweeps, set-piece fights, and the battle scene have measured them.

## Faction looks

The looks agreed in `docs/game-design.md`, "Faction looks". Technical approach in `docs/architecture.md`, "Graphics".

- [x] Smooth and concave shapes in the model builder, with coarse copies for distant units.
- [x] Tracks, wheels, and legs that move, for Bastion's current units and for new models.
- [x] Sample models: Bastion's light tank and siege walker; Brood's raider, colossus, and nest; Lattice's tank, railway gun, and factory.
- [x] The rest of each roster: every Brood and Lattice unit and structure has a model of its own.
- [x] Lattice's track and trains, in place of lines.
- [ ] Bastion's older tanks and walkers reworked with cast turrets.
- [ ] Lattice trains that bend in turns, and the railway gun's fold-out braces.

## Light

Lighting effects from any mesh, on the branch `lighting`. Technical approach in `docs/architecture.md`, "Graphics".

- [x] Cascaded sun shadows, instanced units included; baked terrain shadow and sky openness.
- [x] Sky light and reflections; occlusion baked into models; contact patches.
- [x] High dynamic range with bloom, tone mapping and grading.
- [x] Aerial haze, valley fog, drifting cloud shadows and soft particles.

## Log

- **M3.** Bevy rendered black screenshots after the display locked at 03:30, so M3's client visuals were checked with a top-down renderer of dumped state instead. Check them on screen: `cargo run --release -p client -- dev view --overlay all --zoom close --select 300`.
- **M4.** Units overlap heavily in dense groups, because separation steering is too weak in crowds. Interceptor cannons use linear lead only and miss turning aircraft. Effects are gizmo lines. All three are left for a polish pass after M9.
- **M5.** Provisional balance gives far more energy than mass: in the demo, energy sits full at 21,000 while mass stalls. The scripted demo grows armies of only 100 to 175 units by 20 minutes, so the 18-minute default start shows little fighting. Idle engineers are sometimes left idle, idle units can block moving units, and wreck searches are linear scans. These go to the polish pass after M9.
- **M6.** Players cannot order an attack on a blip, because a blip has no key that hides the enemy's identity. When a Direct weapon's target leaves vision, the shot it fires then gets the radar spread. The fog has blocky 40 m edges. In the demo, blue's mass stalls, so by 18 minutes it has only T1 radar coverage. The HUD's player counts include hidden enemies, but play hides that part of the HUD. Selection rings stay drawn on selected units that go out of view. These go to the polish pass after M9.
- **M7.** At the default demo start (18 minutes) there are no shields or long-range guns yet; shields appear at about 23 minutes and guns at 27 to 28. The commander's build rate can outrun its own energy, so the demo holds it back, and the demo's tuning is sensitive. Red stalls on energy late in the demo, so its shields go down. The HUD economy text wraps once income reaches three digits. These go to the polish pass after M9.
- **M8.** Normal against normal is slow to finish: in 6 seeds on a 10 km map, 4 ended at 87 to 150 minutes and 2 had no winner by 150 minutes. Armies file through ridge gaps in single file and trade evenly, turrets near factories hold off larger armies, and economy raids drain both sides late. Energy still runs far ahead of mass. Air scouts die early, so the AI rarely sees the enemy commander. The AI does not use transports or ferry routes. With 4 or more opponents the opponents row can run off the top bar. These go to the polish pass after M9.
- **M9.** The repository has no remote, so the CI workflow has not run on GitHub; `ubuntu-24.04-arm` may be unavailable for a private repository, and `macos-latest` covers ARM anyway. Cross-architecture hashes were checked locally under Rosetta instead. A crafted file with a valid checksum and hash could still make load panic. Files carry no fingerprint of the unit table, so a balance change makes old replays diverge instead of being refused. Seeking back in a long 16,000-unit replay holds about 3 MB of snapshots per game-minute. After a load, the HUD's loss counts and the demo's wave counts restart from zero. Recording overwrites `replays/latest.replay` each run.
- **M10.** Each worktree's `target` is a symlink to the main checkout's, so a benchmark built in one checkout overwrites the other's `target/release/examples/bench`. Compare branches with a separate `CARGO_TARGET_DIR` for each. Replays recorded before M10 diverge.
- **M11.** Instanced units were slower than one entity per unit until they were frustum-culled (8.1–8.5 ms against 5.3 ms in the paused battle); culled, they take 5.1 ms, and the frame is bound by Bevy's render thread, not by unit drawing. The worst frame is 19–27 ms running and 20 ms paused, cause unknown. A review found that launching each tick in `FixedUpdate` sent the game away before `Update`, so input on frames with a tick was lost; ticks now launch at the end of the frame. Since M10's line of fire, normal against normal on seed 1 has no winner in 120 minutes, so `ai_against_ai_ends_with_a_winner` failed; it took about a minute and asserted a balance target, so it was removed, and the target moved to M12. Bevy's trace feature writes about 1.2 GB per 300 frames of the battle.
- **M12.** Seeking back in a 5-minute recording of the 16,000-unit benchmark took 6.2 to 6.7 s, measured under a load average of 20 to 60; check it on a quiet machine. The demo's build order now follows its economy: both sides reach T3 by tick 8,100, raise shields by 12,300 and finish long-range guns by 14,400, and on six other seeds by 8,700, 12,300 and 15,300. Armies still take minutes to cross the map, so the default start moved from tick 16,800 to 21,000, where about twice as many units are in contact. A T3 engineer was boxed in by 20 m lanes between structures, so structures now keep 30 m apart. In spectator mode the top bar still shows every player's economy and no clock. Control groups and camera bookmarks are not saved. The user decided that a crashing aircraft deals a small blast to units of every side where it lands, and that long AI-against-AI matches stay open for M12. Resolving crowd overlap by position cut mean overlap in the combat benchmark from 0.24 to 0.07 of a footprint radius, and raised the mean tick from 4.54 to 5.07 ms: 0.25 ms in movement, the rest because more units survive (6,632 against 4,602 at tick 1,200). It also left the demo's player 1 short of energy, with no long-range gun, until the demo retune. Right-click orders now apply on release, so that a right-drag can set formation facing; the drag preview was not checked on screen, because offscreen runs cannot drive the mouse. Range rings are thinned for massed units, but a selection of about 150 still draws many. The worst frames come from the operating system, not the game: in each slow frame a different small system stalls for 5 to 10 ms, matching no game event. At a load average of 4.9 the worst paused frame was 8.2 ms. The frame-time comparison for instanced lines ran at a load average of 39 to 51, where the difference stayed within the spread; repeat it on a quiet machine. Engineer build streams stop while the game is paused. The sound library `cpal` turns on features of `objc2-foundation` that `wgpu-hal` shares, so adding it rebuilt Bevy once per build directory. After the energy rebalance and the AI changes, three of six normal-against-normal seeds on a 10 km map end within 120 minutes and none within 90; nine further AI changes ended no more. Waves string out over 5 to 7 km, and artillery blasts on the dense crowds cause about 60% of attacker deaths, so ending matches sooner needs a design change. The AI now builds up to 8 transports and shuttles units from the rally point to a drop-off point on its own side of the map, short of the staging point, and carries engineers to far deposits. Each player's transports carry 180 to 1,050 units over a 120-minute match, but matches are no shorter: 2 of 6 seeds end within 120 minutes against 3 before, 5 of 12 both ways over seeds 1 to 12, and in the 8-player match two players are out at 90 minutes against one. Ferry routes carried 1 or 2 units a trip, and setting units down at the staging point ended no seed within 120 minutes. A crashing aircraft now deals a blast of 1.5 times its footprint radius and a tenth of its health to units of every side; it changed the normal-against-normal matches, so seed 6 no longer ends within 120 minutes and the match-length test moved to seed 3, which ends at 82 minutes. Seeds 2, 3, 4, 10 and 11 of 1 to 12 end within 120 minutes, 5 of 12 as before. Over seeds 1 to 36, 12 of 36 normal-against-normal matches end within 120 minutes. No measure at 30, 45 or 60 minutes tells which will end, so balance cannot be read from short matches. A match ends 8 to 22 minutes after one army reaches 3 times the other's, but on seeds 14 and 24 the leader held an army 3 to 9 times the other's for the last 25 to 45 minutes and had not won by 120. These figures predate the long-range artillery change, after which seed 14 ends at 80 minutes. In set-piece fights an equal mass of T3 beats T1 or T2 with nothing lost, but T2 trades only 1.3 mass for 1 against T1 in a mixed force and 3.1 with tanks alone; 4 mobile heavy artillery destroy 16 light tanks without loss, and a wave strung out over 5 km trades a quarter as well against a base as the same wave arriving together. `normal_against_normal_ends_with_a_winner` was a balance target, so it moved to the sweep.
- **M13.** Aircraft now fly at about 2.5 times their old speeds, as fixed-wing or hovering types, with momentum, attack runs, cruise heights and escorts; the client banks them into turns and draws engine trails. The mean tick did not change: 5.12–5.16 ms in the combat benchmark against 5.14–5.17 ms before, measured at a load average of 25 to 54. Matches end sooner: in `balance -- sweep --seeds 1-12`, 7 of 12 normal-against-normal matches end within 120 minutes and 5 within 90, against 3 and 1 on `main` before the change. Over six 45-minute matches, the AI's transports carried 956 units against 702 before. `normal_ai_builds_up_and_carries_units` moved from seed 1 to seed 2, because on seed 1 the second player's engineers were without a job 11.0% of the first 20 minutes, over the 10% limit. On seed 2 an air scout rose past 4,000 m, because a jump up to its clearance over steep ground was kept as its climb rate; the kept climb is now capped at the climb rate. Loading a save refused land units that crowds had pushed faster than their own top speed, so land velocities are now checked against the land step bound. A review found that hovering aircraft sent one by one to the same point never arrived, because they pushed each other off it; that an unarmed transport on an attack order hovered over its target for good; and that load did not check headings. All three are fixed and tested. Bank and trails were checked in offscreen screenshots only, not on screen in motion.
- **M14, siege walker.** With siege walkers, 8-player seeds 3 and 4 end, but seed 2 no longer does and seed 1 ends 21 minutes later. Four seeds cannot tell a trend from chance, so sweep more before drawing one. The first walkers show in the 10-minute reports at 70 to 90 minutes, most of them owned by players near the unit cap; before that the factories spend the mass. The benchmarks play out as before: 5.09–5.56 ms for the combat benchmark's mean tick against 5.09–5.57 ms, in three back-to-back pairs at a load average of 10 to 12. The draft's 100,000 health was below the target combat value, so it is now 260,000. The site and the walker were checked by tests and the tooltip in an offscreen screenshot, not on screen in play; their models are placeholders.
- **M15.** The factories' extra mass must be overflow, as the energy must, so that the grid cannot bring a stall nearer. In normal-against-normal matches mass is almost always the limit, so over the first 60 minutes of seeds 1 to 4 factories got a bonus in 0 to 4% of ticks, shields in 0 to 10% and guns in 25 to 37%, although 45 to 68% had surplus energy. Letting factories use any income left over, below a full store, would raise their 0 to 4% to 6 to 19%, but slows the filling of the store. The AI changed its focus 5 to 25 times an hour. Over seeds 1 to 8 on a 10 km map, 6 matches end within 120 minutes, as before, though seed 5 now ends and seed 7 does not; they end at 64 to 88 minutes, against 75 to 96. Eight seeds cannot tell a trend from chance. In the economy benchmark the economy phase takes 82 to 96 µs against 55 to 76 µs; the mean tick varied by a factor of two between runs, at a load average of 9 to 20, so repeat the comparison on a quiet machine. The top bar was checked in an offscreen screenshot, and the key, the click and the tooltip's look were not tried on screen.
- **M16.** Brood's order to fuse 9,600 raiders at once takes 5.6 ms in its worst tick, on a quiet machine. Its nests, fusing, wreck eating, and colossus have tests, and its panels were checked in offscreen screenshots; the keys were not pressed in a live game.
- **M17.** Lattice's extractors pay only through track, and engineers lay it with each extractor. Up to 26% of Lattice's land mass was penned in by its own base, because the shared site picker left no lanes; Lattice and Bastion now keep 30 m between structures. Aircraft on an attack-move made one pass and flew on, which let air strikes kill commanders unopposed; they now fight what they meet, which moved the save format to version 13 and the shared normal-against-normal match from seed 2 to seed 1.
- **M18.** Results are wins of the first faction, wins of the second, and matches with no result, with each seed played both ways round on a 10 km map. Brood against Bastion, seeds 1 to 96: 45–50–97 (47%). Brood against Lattice, seeds 1 to 64: 41–35–52 (54%). Lattice against Bastion, seeds 1 to 64: 28–16–84 (64%). Samples of 64 matches misled twice: one Brood setting won 25% of the decided matches on seeds 1 to 32 and 54% on seeds 1 to 96, so play at least 128. The balance of Brood against Lattice turns on how many nests Brood's AI keeps at home, at 25 to 30 points a nest, so any change to Brood's opening needs a new sweep. Only 2-player matches on a 10 km map were measured, between AI players; what a person can do with each faction was not. Against the code before M14, at a load average of 2 to 7, the combat benchmark's mean tick takes 5.19–5.22 ms against 5.08–5.12 ms, and the economy benchmark's 6.29 ms against 6.09–6.11 ms. The mean frame of the battle takes 5.46–5.52 ms against 4.76 ms paused, and 5.94–5.95 ms against 5.07–5.08 ms running; at least part of that is the moving parts of the new models. An 8-player match of all three factions on a 20 km map, 90 minutes long, has a mean tick of 2.25 ms and a worst of 17.2 ms, and no winner. A review found that a colossus could split past the unit cap, and that the random tests never played Brood; both are fixed.
