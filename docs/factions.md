# Factions

The factions, their matchups and their experimentals were agreed with the user. The numbers and the rules under each "Provisional rules" heading are Claude's design calls, for review. Names are placeholders.

## Overview

| | Bastion | Brood | Lattice |
|---|---|---|---|
| Theme | Industrial fortress | Self-replicating machines | Automated logistics empire |
| Base | A few dense fortresses | Scattered nests | A network across the map |
| Main decision | Where surplus energy goes | When to fuse | What to mass-produce, and where to lay track |
| Army | Tough, slow, mostly T3 | Expendable, always changing | Large batches of the same unit |
| Weakness | Slow to move, can be gone around | Area damage and early turrets | Its lines can be cut |
| Experimental | Siege walker | Colossus | Railway gun |

## Matchups

The counters are soft: each pairing aims at 45 to 55% wins over many seeds. `cargo run --release -p ai --example balance` measures this, and no test asserts it.

- **Lattice over Bastion.** Lattice out-produces a fortress and moves attacks between fronts by rail. Bastion answers with long-range guns aimed at hubs.
- **Brood over Lattice.** A long network has more track than it can guard. Lattice answers with fortified junctions, reinforcement by rail and the railway gun's piercing shot.
- **Bastion over Brood.** Artillery and turrets punish crowds. Brood answers by taking the map early and eating wrecks.

With each faction in turn as player 1, on a 10 km map to 90 minutes (`cargo run --release -p ai --example balance -- sweep --seeds 5001-5256 --both --minutes 90 --factions A,B`), 1212 of 1536 matches end, half of those by 63 minutes. The results are wins, losses, and undecided matches, then the share of decided matches won with its standard error.

| Pairing | Seeds | Result | Wins | Decided | Median end |
|---|---|---|---|---|---|
| Bastion against Brood | 5001 to 5256 | 166–180–166 | 48.0% ± 2.7 | 68% | 64 min |
| Brood against Lattice | 5001 to 5256 | 201–184–127 | 52.2% ± 2.5 | 75% | 42 min |
| Lattice against Bastion | 4001 to 4256 | 225–256–31 | 46.8% ± 2.3 | 94% | 65 min |

The three pairings are in the band, but with these standard errors a true share just outside it is not ruled out for Bastion against Brood or for Lattice against Bastion. No tuning had used these seeds. Before the last tuning, marching blocks were made to keep their ranks (see Movement in [architecture.md](architecture.md)), and Brood then won only 70–100 against Lattice (41.2%) on seeds 113 to 240. Two home nests in place of 3 brought that to 94–90 on the same seeds; the number acts on this pairing alone. A first check on seeds 4001 to 4256 gave Brood 190–189 against Lattice (50.1%), but Bastion 136–171 against Brood (44.3%). Brood's siphons went from 1.8 and 3.42 mass/s to 1.79 and 3.4, and its two pairings were checked again on seeds 5001 to 5256. The siphons do not touch Lattice against Bastion.

Four changes since the results further down produced these: marching blocks keep at least 80% of their pace and keep their ranks, Bastion's and Lattice's AI save up their bombers for raids on the enemy commander, and Brood's siphons and Lattice's T3 extractor give more. If income only makes a faction stronger or weaker overall, the log-odds of the three pairings add up to a total that no income changes. Set that total first, with something that acts on one pairing more than on the others, such as the size of the raids or the number of Brood's home nests. Then level the pairings with income.

### Earlier measurements

These are from the old maps, marches, and AI. They show what each change did at the time, and their win shares no longer hold.

Lattice against Bastion, over seeds 1 to 64 on a 10 km map with each in turn as player 1: 44 of 128 matches ended within 120 minutes, and Lattice won 28 of them (64%), 14 of 25 as player 1 and 14 of 19 as player 2. That is above the aim, though with so few matches decided the true share could be anywhere from about 49 to 76%.

What Lattice's T3 extractor gives moves both of its pairings, over the same seeds, and no value tried then put both in the band. Each cell has wins, losses, and undecided matches; the 16.5 run against Bastion was stopped at 64 matches, once Brood's result had ruled the value out.

| T3 rail extractor | Lattice against Bastion | Brood against Lattice |
|---|---|---|
| 18 mass/s | 27–17–84 (61%) | 39–44–45 (47%) |
| 17 mass/s, chosen then | 28–16–84 (64%) | 41–35–52 (54%) |
| 16.5 mass/s | 7–7–50 | 43–28–57 (61%) |
| 16 mass/s | 26–31–71 (46%) | not measured |

At 17 mass/s, 76 of the 84 undecided matches stopped under the stall rule, mostly at 90 minutes, and 8 ran to 120 minutes. The rest of this paragraph was measured at 18 mass/s, where 22 ran to 120 minutes. In 21 of those 22 Lattice had the larger army at the end, at least twice Bastion's, so more time would probably raise its share. In the stalled matches looked at in detail, from 50 to 90 minutes, the incomes are about equal, both armies grind in the middle of the map, neither commander is hit, and Bastion rebuilds to parity after Lattice's lead at 50 to 60 minutes. A railway gun in place there kills 8,000 to 19,000 mass in 5 minutes, but Bastion's long-range guns appear to wear them down where they stand. Building the guns with spare mass and rejoining stranded ones cut the undecided matches on seeds 1 to 32 from 50 of 64 to 41. Upgrading three times as many factories while the mass store is full did not help on seeds 1 to 12: 16 of 24 undecided against 13, and Lattice won 6 of the 8 that ended.

The figures above predate the longer point defence. Its effect was measured on seeds 1 to 16, both ways round, on a 10 km map to 120 minutes, so 32 matches in each cell. Each cell has wins, losses, and undecided matches. Lattice's gun posts reach less far than the others' turrets because at 290 and 370 m they stopped Brood's early strike, which gives Brood its wins.

| Point defence | Lattice against Bastion | Brood against Lattice | Bastion against Brood |
|---|---|---|---|
| Old ranges | 11–6–15 | 8–21–3 | 25–7–0 |
| Long, gun posts at 290 and 370 m | 5–3–24 | 1–29–2 | 26–6–0 |
| Long, gun posts at 220 and 300 m, chosen | 11–2–19 | 7–22–3 | not affected |

The samples show the change between rows on the same seeds. They are too small to give the win shares themselves.

Keeping track and buildings apart then moved Lattice against Brood far out of the band, and it has not been retuned. On seeds 1 to 32, both ways round, on a 10 km map to 90 minutes, Lattice's wins, losses, and undecided matches against Brood went from 18–14–32 to 34–2–28, and against Bastion from 11–0–53 to 12–1–51. In matches to 45 minutes with Lattice as player 1, Brood wins 1 of 32 with the rule, 5 if buildings may stand on track, and 8 if track may also run through buildings.

## Common rules

- Each player has one faction for the whole match, chosen at the start. Every player can see every other player's faction.
- The factions share roles, such as engineers, scouts and anti-air, with separate stats. Shields and long-range artillery structures are Bastion's alone.
- All factions keep mass and energy, wrecks, intel, commanders and the unit cap.

### Provisional rules: setup

- The faction is part of the match setup and cannot change once the first tick has run. Every player is Bastion unless told otherwise.
- An order to build, queue or upgrade to another faction's type is ignored, for people and AI players alike.
- The commander is the same for every faction.

### Provisional rules: experimentals

- Experimentals are tier 4, cost about 20,000 mass and 200,000 energy (Brood's colossus is fused from 19,200 mass and 153,600 energy of units), and count as one unit toward the cap.
- T3 engineers build Bastion's and Lattice's experimentals in the open, from a site that several engineers can work on. The site can be seen, attacked and cancelled like a structure's. When it is complete, the unit stands in its place.
- An experimental cannot board a transport. Its wreck holds 80% of its mass, as others do.
- The site is a T3 structure with the unit's cost. It blocks the ground while it stands, and engineers can repair it. The unit starts with the share of its health that the site had. Factories cannot build experimentals.
- At the unit cap, a finished site waits until a place is free, and takes it before any factory does. Until then it can be hit, or cancelled with a refund, so its mass is not lost.
- An experimental's combat value per mass is about 2× that of T1, against 1.7× for T3, and counts its shield.
- In a formation, experimentals stand in rows of their own in front.

## Bastion

The faction the game started with. It keeps its roster, factory tiers, shared queues, shields and long-range guns.

### Provisional rules: power grid

- The player sets the grid's *focus*: balanced, factories, shields or guns. The change takes effect at once.
- *Surplus energy* is the income left over after all spending that does not fit in a full store. The grid spends only surplus, so it can never stall the economy.
- Surplus sent to factories raises their build rate by up to 50%, and they use mass and energy at the higher rate. The extra mass must be overflow too, so the bonus needs a full mass store. A factory that took its extra mass from the store would bring the next stall nearer.
- Sent to shields, surplus raises regeneration by up to 3×, for the siege walker's personal shield as well. It costs 2.5 energy per extra point of health, which is what a generator's upkeep pays for its own regeneration. A shield that is down gains nothing.
- Sent to guns, surplus shortens the reload of turrets and long-range artillery by up to a third. It costs 1 energy per extra point of damage: 133 energy/s for a long-range gun and 50 for a T2 point defence.
- The share of the full bonus is the surplus divided by the demand of everything in focus that can use it in that tick: factories with a unit in production, damaged shields, and guns that are reloading.
- Balanced gives each of the three a third of the surplus. What one cannot use does not go to the others, so a focus gets more from a small surplus.
- A match starts balanced. Only Bastion players have a grid.
- The AI sets the focus to shields when one falls below half its health, until all are above 90%. Otherwise it picks guns when an armed enemy is within 50 m of a turret's range, until none is within 250 m of it. Otherwise it picks factories, unless mass is short and a long-range gun has a known structure in range; then it picks guns.

### Provisional rules: siege walker

- Health 260,000, speed 4 m/s, footprint radius 18 m. The first draft had 100,000 health, which gave it less combat value per mass than T3 units.
- A personal shield of 20,000 regenerates 100/s and needs no energy. It absorbs a whole shot with no blast, as a generator's bubble does. Once down, it returns at half its pool after 20 s. A crashing aircraft's blast goes through it.
- Twin siege cannons reach 400 m and fire every 4 s, for 36,000 damage with a 10 m blast. Rapid light shells of the same damage per second killed 33 assault walkers without losing any health, because a shell that kills a walker wastes little; heavy, slow shells waste most of their damage on small units.
- Anti-air flak covers it to 250 m, for 60 damage every 0.5 s with a 12 m blast.
- It takes a T3 engineer 500 s to build, and five of them 100 s.
- One siege walker beats an equal mass of assault walkers in the open, and breaks a line of 26 T2 point defences held by T3 units on which the same mass of assault walkers dies.

## Brood

### Provisional rules: roster

- Seven T1 types come from nests: drone, gnat (air scout), raider, spitter (artillery), needler (anti-air), wasp (fighter) and stinger (gunship). There is no land scout. The rest are reached only by fusing. [units.md](units.md#brood) lists them.
- Raiders fuse into maulers, then ravagers; spitters into lobbers, then bombards. Needlers, wasps and stingers stop at T2, as thorns, hornets and locusts. Drones and gnats do not fuse.
- One for one, the T1 combat units have less than half the health of Bastion's and cost half as much or less. The land units are faster, and every gun is shorter. Their combat value per mass is lower too, because fusing gives higher tiers for nothing.
- Brood has turrets and radar, but no shields, long-range guns or transports.

### Provisional rules: economy

- Drones, the only engineers, build every Brood structure. They are cheap and build at the T1 rate.
- A *nest* is the only factory. It builds T1 land and air units and cannot be upgraded. A finished nest also gives 0.4 mass/s. Of two nests less than 150 m apart only the older one pays, so a wide base earns more than a dense one. The first draft gave 1.5 mass/s, which paid for a nest in under three minutes.
- Extractors, generators and spine turrets upgrade once, in place, to T2. Extractors give 1.79 mass/s, and 3.4 at T2, against Bastion's 2, 6 and 18.
- Every Brood land combat unit eats wrecks: an idle one, or one on an attack-move with no target, takes mass from a wreck within 20 m of its edge at 2 mass/s. Its owner gains half of what it takes. It never leaves its path to do so. Aircraft do not eat.

### Provisional rules: fusing

- Four units of one type fuse into one of the next type in its line. Fusing costs nothing but time: the units gather, then take 5 s, during which they cannot fire and can be hit.
- A new order to a member, or its death, ends the fusion for its whole set. So does failing to gather within 60 s, or 120 s for a colossus. The others are left idle.
- The fused unit holds the sum of the four units' mass, and its combat value follows the tier table: about 1.3× per mass at T2 and 1.7× at T3. Its health starts at the mean health share of the four.
- A player orders a selection to fuse, or sets a nest group to *auto-fuse*, which fuses its idle units within 150 m of the rally point up to a chosen tier: off, T2, T3 or colossi.
- Fusing frees unit-cap slots: 4 become 1. The units that fuse leave no wrecks and do not count as losses.

### Provisional rules: colossus

- Fused from 40 T3 land units of any type, in 20 s. Speed 6 m/s, footprint radius 18 m, with heavy claws (a short-range blast) and a spine volley against land and air.
- It holds the mass of what went into it: 640 T1 units, or 19,200 mass, in line with the other experimentals. The first draft took 12 units, or 5,760 mass. Its health is 220,000, so that its combat value per mass is 2× that of a raider, as the tier table asks.
- One colossus beats the 40 ravagers it is fused from and keeps most of its health, but loses narrowly to an equal mass of assault walkers, whose guns reach further than its claws.
- On death it splits into 40 T1 raiders, one for each unit in it, and leaves a wreck with 80% of its mass, less what the raiders hold. At the unit cap it gives only as many as fit, and none once its owner is defeated.

### Provisional rules: AI

- It takes deposits with several drones at once, spreads nests 150 m apart, and sends waves of T1 units early. Its nests fuse to T2 from 6 minutes and to T3 from 20 minutes. From 35 minutes it fuses colossi. With 60 mass/s or more and no threat to its base, it keeps up to 40 T3 units at the rally point for one instead of sending them out in waves.
- Bastion's AI answers a Brood enemy with early turrets, more artillery and bombers, and puts production before upgrades until it has an army.
- Against Bastion, before the bomber raids (see the start of this file for the result since), on seeds 1 to 96 (10 km, 90 minutes) with each in turn as player 1, Brood wins 45, Bastion 50, and 97 stall. That is 47% for Brood, with a standard error of about 5 points, and fits the aim of Bastion slightly ahead. What a T2 siphon gives sets the result: over the same matches Brood wins 41% at 2.75 mass/s and 52% at 2.9. Small samples mislead here: before Bastion's lanes, one setting gave 14 wins to 15 on seeds 1 to 32 and 19 to 8 on seeds 33 to 64. All but 2 of Brood's wins come within an hour, and Bastion, with about 4 times Brood's income by then, wins from 64 minutes on.
- Against Lattice it fights by rules of its own, because Lattice's income runs away from 30 to 45 minutes, when its extractors reach T3. Brood has to win before that. With the shared waves it had the larger army for 45 minutes and won no match: the army gathered 6.5 km from Lattice, walked for 5 to 8 minutes, and died a few units at a time.
- *Outpost.* Against Lattice the army gathers 3 km from the enemy start. The first 2 nests stand at home, and from 2.5 minutes the next ones go up behind the outpost, so most units are born and fused at the front. The commander stays at home and builds none of those.
- *Strike.* Once 2,500 mass waits at the outpost, it goes for the enemy base in one mass. While at least 1,500 mass is still fighting there, groups of 800 follow. Two thirds of its units are spitters, since lobbers and bombards outrange Lattice's tanks and gun posts, and it builds no aircraft but scouts. Turrets at home come 15 minutes later than usual and stay T1.
- *Raids.* From 10 minutes, 2 packs of raiders and maulers go for Lattice's extractors, outlying hubs and junctions. They choose targets out of reach of known turrets and away from enemy units in sight, eat the wreck, and go on to the next. Raids alone won no match on seeds 1 to 12.
- Against Lattice, before track kept clear of buildings and before the bomber raids (see the start of this file for the result since), on seeds 1 to 64 (10 km, 90 minutes) with each in turn as player 1, Brood wins 41, Lattice 35, and 52 reach no result. That is 54% for Brood, with a standard error of about 6 points. All but two of Brood's wins come between 24 and 41 minutes. The number of nests kept at home sets the result, and steeply: with Lattice's T3 extractor at 18 mass/s, Brood wins 47% with 3, 79% with 2, and on seeds 33 to 64 it wins 21% with 4. Anything that slows or speeds Brood's opening can therefore move this match-up a long way.
- Colossi are rare against Lattice, because the strikes take the T3 units first. In 8 matches at 18 mass/s, played to a result, one Brood AI fused a colossus: seed 13 as player 2, at 42 minutes. It lived for 18 minutes. The AI holds back T3 units for one only above 60 mass/s of income and with no enemy land unit near its base.

## Lattice

### Provisional rules: roster

- 16 units over three factory tiers, listed in [units.md](units.md): engineers, an outrider, tanks, field guns, anti-air carriers, a spotter plane, fighters, and a bomber. There are no missiles, gunships, or transports, and T2 adds no field gun or anti-air carrier of its own.
- Units give the same combat value per mass as Bastion's of the same tier, in smaller and cheaper bodies: a tank costs a fifth to a third less mass and has less health.
- Factories are about an eighth cheaper than Bastion's, and turrets a fifth cheaper, weaker, and shorter in range. There are no shields and no long-range artillery structures.

### Provisional rules: rail

- A *hub* is a structure. The commander's start gives each Lattice player one free hub. Another costs 200 mass and 2,000 energy, and has 3,000 health.
- Track is a graph of hubs, junctions and extractors. A *junction* is a small, cheap structure (10 mass, 400 health), and a link joins two rail structures at most 200 m apart over ground that land units can cross. Track itself cannot be hit; destroying a junction cuts its links.
- Placing an extractor or hub also places the junctions of the shortest valid route to the nearest linked rail structure, as engineer jobs. The junctions are built first. The search for a route has a fixed limit; if it finds none, the site is built without track. The player can place further junctions by hand, and every pair in reach links by itself, which makes loops.
- Track does not run through buildings (decided by the user). Routes for new track go round them, and no link forms across one. A player cannot build on their own track, finished, unfinished, or ordered. Junctions and extractors are the exception: track then links to them. If track gets to a site before the engineer does, the engineer drops the job.
- Another player may build on track, which cuts it there until the building is gone. Nothing warns that player of the track, since that would give away track they cannot see.
- An extractor pays only while a path of finished links joins it to a finished hub.
- Links are recomputed when structures change, never every tick.
- Track shows as rails on a pale bed that follows the ground. The strip between the rails glows while the track joins a hub, and is dark, with a red line over it, once it is cut off. At strategic zoom both are lines.

### Provisional rules: riding

- Land units ordered to a point at least 400 m away go by rail if that takes at most 80% of the time to walk. They walk to a hub, ride to the hub that gets them to the point soonest, and walk on. They ride at 50 m/s. Alt with a right-click orders a plain march instead.
- Units ordered together get off together: each waits at the last hub, still off the map, for the rest, for at most 30 s. Then they go on as one group.
- Units with a footprint radius over 12 m cannot ride. Nor can the commander.
- Units board only at a hub they can walk to: every unit of the order must fit through the ways between the structures round it. Units shut out of their hub while they wait go on by foot.
- Each hub sends off at most 8 units a second, from within 60 m of it. Riders are off the map, as a transport's passengers are.
- A rider shows as a wagon with a container in the team colour, and the first of each run as an engine. The hub sends units off 5 m apart, nearer together than a tank is long, so the units themselves do not show.
- If the track ahead is cut, riders take another route if one exists, else get off at the last rail structure they passed. Riders whose track is destroyed under them lose nothing but the ride: they go back to the last rail structure they passed.

### Provisional rules: assembly lines

- Each factory builds each successive unit of the same type 5% faster, up to twice its normal rate, with mass and energy drained at the higher rate. Building another type, or standing idle for 30 s, resets it.
- The bonus belongs to one factory. Factories that share a queue each keep a run of their own.
- Lattice factories upgrade through T1 to T3 as Bastion's do.

### Provisional rules: railway gun

- It moves only along its owner's finished links, at 15 m/s, and stops where they end. Health 60,000, footprint radius 16 m.
- It takes 5 s to deploy before it fires and 5 s to pack before it moves. It fires a slug every 20 s to 3,000 m, in a straight line that needs a clear line of fire. The slug deals 60,000 damage to every enemy whose footprint comes within 12 m of its line, until terrain or a shield stops it. The first draft had 5,000 damage within 3 m, a small part of what 20,000 mass of tanks deals.
- The gun has the combat value of an experimental if each slug hits 15 targets, and that counts the full 60,000 damage for each. A slug fired along a formation of 25 T1 or T2 tanks kills 15 of them, three files of five, but it wastes most of its damage on units that small. Fired at 64 assault walkers, it kills 8.
- If its track is destroyed under it, it cannot move until the track is rebuilt, but it can fire.
- T3 engineers build it from a site, as the common rules say. The site must stand within 60 m of its owner's finished track, and the gun starts on the track.

### Provisional rules: AI

- Each factory keeps to one type, chosen by its place among the factories, so its runs are long. Half of the T3 land factories build heavy field guns, a third heavy tanks, and a sixth heavy anti-air carriers. T1 factories stop building combat units once the player has 300 units.
- The network grows to the deposits nearest to it, then in a chain of hubs towards the enemy, one every 1,400 m from 5 minutes in. From 8 minutes in, engineers close loops where two places are close but far apart by rail. Extractors and hubs that have been cut off, and railway guns whose track has been destroyed under them, are joined up again first.
- It leaves 30 m clear round each structure of its base, where there is room, and round each turret at a hub or junction, so that every unit its factories build can walk out. A hub goes without a turret that has no room. Before, up to a quarter of a Lattice army stood walled in by its own base.
- Turrets stand at the hubs nearest the enemy and at the junctions where most track meets.
- The army gathers at the furthest hub that is joined to home, at least 2,800 m from the enemy's start, and not held by the enemy; units that wait further back ride on to it. If the hub falls or is cut off, the army gathers at the one before. A wave from there holds at least a fifth of the land army, or 120 units if that is fewer, so that it arrives together. Aircraft still gather near home.
- Lattice has no shields, so anti-air posts and heavy anti-air carriers guard its commander, and those carriers join no wave. The guard grows from 1,100 mass at 11 minutes to 18,000 at 65, or to the mass of the enemy strike aircraft in sight if that is more, but takes at most a fifth of the army's mass. A little over half goes on 3 to 24 posts, the rest on at most 35 carriers. From 40 minutes the commander stops building and waits 350 m behind the base, among the posts.
- The army is led as Bastion's is, and rides wherever that is quicker. The AI limits its fighters and anti-air carriers by the number of enemy aircraft it sees.
- It builds railway guns from 20 minutes in, one at a time. While its mass store is at least 70% full, every T3 engineer drops its other work to build the next gun, and stays on it until a store falls below 20%. It moves each gun to the track nearest the objective, but no nearer to the objective than 1,200 m.
