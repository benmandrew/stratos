# Plan

Each milestone ends with comprehensive tests, a review, and signed commits. This file holds open work only. The design is in `docs/`, and the checklists and log of finished milestones are in this file's git history, up to `c4f729f`.

## Finished

- **M1 to M9.** Simulation core, viewer, movement, combat, economy, intel, commanders and strategic weapons, AI, and saves and replays.
- **M10 to M13.** Line of fire, graphics, polish, and flight. One item of M12 is open; see "Match length".
- **M14 to M17.** Factions and experimentals, Bastion's power grid, Brood, and Lattice.
- **M18.** Faction balance, on the maps and the point defence of that time; see "Faction balance".
- **Light.** Shadows, sky light, bloom, haze, and fog.

## M19: Large battles

The code is written, reviewed, and unit tested, and the maps are done. No match has been run with the final code, so the values below are first guesses. Routes, formations, battle lines, AI groups, judgement, and fronts, and the effects all wait for this tuning.

### Tuning

- [ ] **Marches.** `cargo run --release -p ai --example balance -- sweep --seeds 1-8 --minutes 40 --no-stop --factions bastion`, then the same with `brood`. The share of marching units that are alone should be at most 14.2% for Bastion and 19.0% for Brood, half of what it was on the old maps. The stuck share was 0.08 to 0.21%, and should not rise.
- [ ] **Massed attacks.** `balance -- scenarios`. A massed wave against a base should trade at least 0.96, its value before formations. The first version of formations traded 0.69; since then, blocks break up on contact, which has not been measured.
- [ ] **AI thresholds.** The strength ratios for an assault and a withdrawal are in `crates/ai/src/brain/judge.rs`, and the flank and artillery timings in `brain/assault.rs`. Check that the AI still attacks, that withdrawals save units, and that flanks arrive with the main group.
- [ ] **Narrow gaps.** Check that large armies use more than one gap. The cost of a crowd counts the queue at sector edges only, so two gaps in the middle of one sector look alike.
- [ ] **Effects.** Look at track marks, dust, smoke columns, burning wrecks, recoil, and debris in the battle scene and on slopes, and measure the frame with `client dev bench 300 --scene battle`, before and after.
- [ ] **Speed.** Tick benchmarks (`cargo run --release -p sim --example bench`, with and without `--economy`) against `c4f729f`. Route costs made the search within a sector use 64 buckets in place of 16, and its cost has not been measured.
- [ ] **Full test suite.** `cargo nextest run --workspace --cargo-profile fast --profile full`. The match-length tests have not run on the new maps and AI, and may need other seeds.

## Faction balance

- [ ] Sweep the three mixed pairings again with `--both`, after the M19 tuning, and tune towards 45 to 55%. Every result below is from the old maps and AI. After the longer point defence and the rule that track keeps clear of buildings, Lattice beat Brood 34–2 and Bastion 12–1 on seeds 1 to 32, both ways round.
- **Before those two changes.** Brood won 47% against Bastion and 54% against Lattice, and Lattice won 64% against Bastion with 84 of 128 matches undecided.
- **Sample size.** Play at least 128 matches: one Brood setting won 25% of decided matches on seeds 1 to 32 and 54% on seeds 1 to 96.
- **Brood's nests.** The number of nests that Brood's AI keeps at home moves its result against Lattice by 25 to 30 points a nest, so any change to its opening needs a new sweep.
- **Power grid.** Factories got a bonus in 0 to 4% of ticks, because mass is almost always the limit. Letting them use income left over below a full store would raise that to 6 to 19%, but fills the store more slowly.
- **Not measured.** Matches of more than 2 players between factions, other than one of 8 players that had no winner in 90 minutes, and what a person can do with each faction.

## Match length

- [ ] Matches between equal AI players last too long: 12 of seeds 1 to 36 ended within 120 minutes on a 10 km map, before flight, and 7 of seeds 1 to 12 after it. The target is about 45 minutes for 8 players on a 20 km map. Waves arrived strung out over 5 to 7 km, which M19's formations and AI groups address, so measure again after the tuning.

## Match speed

- [ ] The user asked for sweeps 10× faster than at `c4a47cf`, and chose to stop short of it. On the old maps and AI, the code did 1.84× the work per core with every result unchanged, and 768 matches took 179 s on three machines against 804 s for the old code on one. Early stopping would add 1.05 to 1.25× on held-out matches. The figures are in "Balance measurement" in `docs/architecture.md`, and all of them need measuring again on the new maps and AI before anyone relies on them.

## Faction looks

The looks agreed in `docs/game-design.md`, "Faction looks".

- [ ] Bastion's older tanks and walkers reworked with cast turrets.
- [ ] Lattice trains that bend in turns, and the railway gun's fold-out braces.

## Checks to repeat

- **On screen, by hand.** Offscreen runs cannot drive the mouse or keys. Not yet tried in a live game: the preview of a right-drag formation, the power grid's button and key, and Brood's fuse keys. Banking and engine trails have not been watched in motion.
- **On a quiet machine.** The worst seek back in a replay (6.2 s for 599 ticks at 16,000 units), the frame cost of instanced lines, and the economy benchmark with the power grid.
- **With the user.** The provisional design calls in `docs/game-design.md` and `docs/factions.md`.
