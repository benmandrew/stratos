# Plan

Each milestone ends with comprehensive tests, a review, and signed commits. This file holds open work only. The design is in `docs/`, and the checklists and log of finished milestones are in this file's git history, up to `c4f729f`.

## Finished

- **M1 to M9.** Simulation core, viewer, movement, combat, economy, intel, commanders and strategic weapons, AI, and saves and replays.
- **M10 to M13.** Line of fire, graphics, polish, and flight. One item of M12 is open; see "Match length".
- **M14 to M17.** Factions and experimentals, Bastion's power grid, Brood, and Lattice.
- **M18.** Faction balance, on the maps and the point defence of that time; see "Faction balance".
- **Light.** Shadows, sky light, bloom, haze, and fog.

## M19: Large battles

The code is written, reviewed, and unit tested, and the maps are done. The march pace and the massed attacks are tuned; the other values are first guesses.

### Tuning

- [ ] **Marches.** `cargo run --release -p ai --example balance -- sweep --seeds 1-8 --minutes 40 --factions bastion`, then the same with `brood`. After the march tuning, 14.5% of Bastion's marching units and 8.9% of Brood's are alone, against targets of 14.2% and 19.0%. Of the 2.37% and 1.86% once called stuck, about 90% were waiting at their place in the block; 0.19% and 0.18% were held up. Waiting members now give way to friends and ranks keep up with each other, which leaves 0.14% and 0.11%, against 0.08 to 0.21% on the old maps.
- [x] **Massed attacks.** `balance -- scenarios`. A massed wave against a base trades 1.04, against a target of 0.96, and one strung out trades 0.53.
- [ ] **AI thresholds.** The strength ratios for an assault and a withdrawal are in `crates/ai/src/brain/judge.rs`, and the flank and artillery timings in `brain/assault.rs`. Other values for the ratios and the assault times changed the share of decided matches by at most 3 points over 96 matches, so they stay. Still to check: that withdrawals save units, and that flanks arrive with the main group.
- [ ] **Narrow gaps.** Check that large armies use more than one gap. The cost of a crowd counts the queue at sector edges only, so two gaps in the middle of one sector look alike.
- [ ] **Effects.** Look at track marks, dust, smoke columns, burning wrecks, recoil, and debris in the battle scene and on slopes, and measure the frame with `client dev bench 300 --scene battle`, before and after.
- [ ] **Speed.** Tick benchmarks (`cargo run --release -p sim --example bench`, with and without `--economy`) against `c4f729f`. Route costs made the search within a sector use 64 buckets in place of 16, and its cost has not been measured.
- [x] **Full test suite.** `cargo nextest run --workspace --cargo-profile fast --profile full` passes on the new maps and AI.

## Faction balance

- [x] Sweep the three mixed pairings after the march tuning, and level them. The results are at the start of `docs/factions.md`.
- **Margin.** Brood won 46.5% against Lattice on seeds 13001 to 13256, with a standard error of 2.4 points, so it could be just outside the band.
- [ ] Give Brood a way to win on 20 km maps. It won 2 of 128 matches there to 120 minutes, and 96 of them did not end. At 70 minutes Bastion earns 136 mass/s to Brood's 91, and Lattice 186 to 106. Income is not the main limit: with production held back for T3 siphons from 20 minutes Brood drew level by 100 minutes, but won 1 of 128 and lost 44 of 64 to Lattice, up from 27. Strikes that grow with income, one mass of 40,000, and an air guard for the commander did not help either.
- [ ] Let land units finish Lattice against Bastion. They finish none of these matches. The staging point of a base assault lies about 1,200 m from the base centre, inside its guns' reach, so the army arrives a few units at a time; staging at 2,000 to 2,800 m did not change this.
- **Sample size.** Play at least 256 matches a pairing: one setting won 46% of decided matches on seeds 1 to 16 and 36% on seeds 17 to 128.
- **Brood's nests.** The number of nests that Brood's AI keeps at home moved its result against Lattice by 25 to 30 points a nest on the old maps, so any change to its opening needs a new sweep.
- **Power grid.** Factories got a bonus in 0 to 4% of ticks, because mass is almost always the limit. Letting them use income left over below a full store would raise that to 6 to 19%, but fills the store more slowly.
- **Not measured.** Matches of more than 2 players between factions, other than one of 8 players that had no winner in 90 minutes, and what a person can do with each faction.

## Match length

- [ ] The target is about 45 minutes for 8 players on a 20 km map, which has not been measured since the bomber raids. In 2-player matches between factions on a 10 km map, `docs/factions.md` gives the share that ends within 90 minutes and the median end. Between two AI players of one faction, on seeds 1 to 8 (`tools/match_speed/golden.csv`), 8 of 8 Lattice matches end within 90 minutes, but only 2 of 8 for Bastion and none for Brood.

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
