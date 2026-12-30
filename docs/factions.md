# Factions

The factions, their matchups and their experimentals were agreed with the user. The numbers and the rules under each "Provisional rules" heading are Claude's design calls, for review. Names are placeholders. Earlier balance results and the reasons for old values are in this file's git history, up to `4b5e486`.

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

With each faction in turn as player 1, on a 10 km map to 90 minutes (`cargo run --release -p ai --example balance -- sweep --seeds 13001-13256 --both --minutes 90 --factions A,B`), 1224 of 1536 matches end, half of those by 64 minutes. Land units finish the losing commander in 53% of them: 99% between Brood and Lattice, 52% between Bastion and Brood, and none between Lattice and Bastion, where bombers and gunships do it. The results are wins, losses, and undecided matches, then the share of decided matches won with its standard error.

| Pairing | Seeds | Result | Wins | Decided | Median end |
|---|---|---|---|---|---|
| Bastion against Brood | 13001 to 13256 | 202–218–92 | 48.1% ± 2.4 | 82% | 58 min |
| Brood against Lattice | 13001 to 13256 | 201–231–80 | 46.5% ± 2.4 | 84% | 60 min |
| Lattice against Bastion | 13001 to 13256 | 180–192–140 | 48.4% ± 2.6 | 73% | 69 min |

The three pairings are in the band, but with these standard errors a true share just outside it is not ruled out for Brood against Lattice. Every number was measured with 2 players on a 10 km map. On a 20 km map to 120 minutes, Brood won 2 of 128 matches, and 96 did not end.

What moves the balance:

- **Order of tuning.** If income only makes a faction stronger or weaker overall, the log-odds of the three pairings add up to a total that no income changes. Set that total first, with something that acts on one pairing more than on the others, such as the size of the raids or the number of Brood's home nests. Then level the pairings with income.
- **Brood's strikes.** The mass that sets out sets the result of each pairing alone, and a smaller one helps Brood. Before extractors upgraded from running income, 10,000 against Bastion gave Brood about 65%, 15,000 gave 53%, and 20,000 gave 37%. Against Lattice, 1,250 gave it 51% and 2,500 gave 40%.
- **Raids that wait.** Between Lattice and Bastion, a longer wait helps Lattice. On seeds 14301 to 14556, before extractors upgraded from running income, a Bastion raid of 300, 350, and 400 aircraft gave Lattice 48.7%, 55.8%, and 60.8% of 512 matches each. Two seed sets of 256 maps can differ by 9 points in this pairing, so tune it on 512 matches or more.
- **Brood's home nests.** They act on Brood against Lattice alone, and steeply: 2 in place of 3 took Brood from 41% to 51% on seeds 113 to 240. Anything that slows or speeds Brood's opening moves this pairing too.
- **Extractor income.** Brood's siphons act on both its pairings, and Lattice's T3 extractor on both of Lattice's.
- **Gun post range.** At 290 and 370 m, Lattice's gun posts stopped Brood's early strike, which gives Brood its wins: 1 win in 30, against 7 in 29 at 220 and 300 m.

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

### Provisional rules: AI

- *Economy.* Bastion and Lattice start extractor upgrades from their running income, as long as they have energy, and do not wait for mass in store. They spend twice what they earn, so the store was full enough only by chance, and T2 came ten minutes late. Bastion runs one upgrade more at a time than the others, and takes its deposits in half the time it once took.
- *Air guard.* T2 anti-air turrets stand within 350 m of the start, where the commander stays: 3 from 15 minutes, growing to 18 at 53 minutes. Raids by strike aircraft ended most of the matches that Bastion lost.
- *Raids.* Bastion's and Lattice's strike aircraft raid the enemy commander once the land army is near it. A raid waits until 10 land units are within 3 km of the enemy start, where an army that gathers for a strike counts, or until it has twice the aircraft it needs, but at most 200. Bastion waits for 350 against Lattice, whose commander stands among anti-air posts and carriers.

### Provisional rules: siege walker

- Health 260,000, speed 4 m/s, footprint radius 18 m.
- A personal shield of 20,000 regenerates 100/s and needs no energy. It absorbs a whole shot with no blast, as a generator's bubble does. Once down, it returns at half its pool after 20 s. A crashing aircraft's blast goes through it.
- Twin siege cannons reach 400 m and fire every 4 s, for 36,000 damage with a 10 m blast. Heavy, slow shells waste most of their damage on small units; rapid light ones of the same damage per second killed 33 assault walkers without the walker losing any health.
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
- A *nest* is the only factory. It builds T1 land and air units and cannot be upgraded. A finished nest also gives 0.4 mass/s. Of two nests less than 150 m apart only the older one pays, so a wide base earns more than a dense one.
- Extractors upgrade in place to T2 and T3, and generators and spine turrets to T2. Extractors give 2.01, 3.81, and 7.4 mass/s, against Bastion's 2, 5.7, and 10.8. The T3 siphon is Brood's only T3 structure.
- Every Brood land combat unit eats wrecks: an idle one, or one on an attack-move with no target, takes mass from a wreck within 20 m of its edge at 2 mass/s. Its owner gains half of what it takes. It never leaves its path to do so. Aircraft do not eat.

### Provisional rules: fusing

- Four units of one type fuse into one of the next type in its line. Fusing costs nothing but time: the units gather, then take 5 s, during which they cannot fire and can be hit.
- A new order to a member, or its death, ends the fusion for its whole set. So does failing to gather within 60 s, or 120 s for a colossus. The others are left idle.
- The fused unit holds the sum of the four units' mass, and its combat value follows the tier table: about 1.3× per mass at T2 and 1.7× at T3. Its health starts at the mean health share of the four.
- A player orders a selection to fuse, or sets a nest group to *auto-fuse*, which fuses its idle units within 150 m of the rally point up to a chosen tier: off, T2, T3 or colossi.
- Fusing frees unit-cap slots: 4 become 1. The units that fuse leave no wrecks and do not count as losses.

### Provisional rules: colossus

- Fused from 40 T3 land units of any type, in 20 s. Speed 6 m/s, footprint radius 18 m, with heavy claws (a short-range blast) and a spine volley against land and air.
- It holds the mass of what went into it: 640 T1 units, or 19,200 mass, in line with the other experimentals. Its health is 220,000, so that its combat value per mass is 2× that of a raider, as the tier table asks.
- One colossus beats the 40 ravagers it is fused from and keeps most of its health, but loses narrowly to an equal mass of assault walkers, whose guns reach further than its claws.
- On death it splits into 40 T1 raiders, one for each unit in it, and leaves a wreck with 80% of its mass, less what the raiders hold. At the unit cap it gives only as many as fit, and none once its owner is defeated.

### Provisional rules: AI

- It takes deposits with several drones at once, spreads nests 150 m apart, and sends waves of T1 units early. It wants one more nest every 47 s. While 300 mass or more lies unspent it builds nests faster, and the commander adds some at home. Power cells upgrade only while the energy income is below 1.5 times the need. Siphons go on to T3 from 20 minutes, with spare mass alone: nests never wait for them. On a 20 km map there is seldom any to spare, so few reach T3 there. Its nests fuse to T2 from 6 minutes and to T3 from 20 minutes. From 35 minutes it fuses colossi. With 60 mass/s or more and no threat to its base, it keeps up to 40 T3 units at the rally point for one instead of sending them out in waves.
- Against Lattice and Bastion it fights by rules of its own, given below. The shared waves won no match against Lattice, because the army walked for 5 to 8 minutes and died a few units at a time. Against another Brood it keeps to the shared waves, because a Brood that struck from an outpost lost 33 of 34 decided matches to one that did not, and it takes its deposits 1.5 times faster. Against the others that would take the mass from its strikes.
- Bastion's AI answers a Brood enemy with early turrets, more artillery and bombers, and puts production before upgrades until it has an army.
- *Outpost.* The army gathers 3 km from the enemy start. The first 2 nests stand at home, and from 2.5 minutes the next ones go up behind the outpost, so most units are born and fused at the front. The commander stays at home and builds nests only there.
- *Strike.* Once enough mass waits at the outpost, it goes for the enemy base together: 1,250 mass against Lattice, and 8,000 against Bastion. While at least 1,500 mass is still fighting there, groups of 400 and 2,500 follow. Lattice's income runs away from 30 to 45 minutes, when its extractors reach T3, so Brood has to strike it early. Against Bastion it wins between 10 and 50 minutes, or not at all.
- Against Lattice, two thirds of its units are spitters, since lobbers and bombards outrange Lattice's tanks and gun posts, and it builds no aircraft but scouts. Turrets at home come 15 minutes later than usual and stay T1.
- *Large maps.* Against an enemy that starts more than 10 km away, as on a 20 km map, it keeps its army and nests at home, sends the shared waves, and takes deposits 1.8 times further out. At that distance it lost its front nests faster than it could replace them. It still wins only 2 of 128 matches there. From 70 minutes Bastion earns 1.5 times its income, and Lattice 1.4 to 1.8 times.
- *Raids.* Against Lattice, from 10 minutes, 2 packs of raiders and maulers go for Lattice's extractors, outlying hubs and junctions. They choose targets out of reach of known turrets and away from enemy units in sight, eat the wreck, and go on to the next.
- Colossi are rare against Lattice and Bastion, because the strikes take the T3 units first.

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
- It takes 5 s to deploy before it fires and 5 s to pack before it moves. It fires a slug every 20 s to 3,000 m, in a straight line that needs a clear line of fire. The slug deals 60,000 damage to every enemy whose footprint comes within 12 m of its line, until terrain or a shield stops it.
- The gun has the combat value of an experimental if each slug hits 15 targets, and that counts the full 60,000 damage for each. A slug fired along a formation of 25 T1 or T2 tanks kills 15 of them, three files of five, but it wastes most of its damage on units that small. Fired at 64 assault walkers, it kills 8.
- If its track is destroyed under it, it cannot move until the track is rebuilt, but it can fire.
- T3 engineers build it from a site, as the common rules say. The site must stand within 60 m of its owner's finished track, and the gun starts on the track.

### Provisional rules: AI

- Each factory keeps to one type, chosen by its place among the factories, so its runs are long. Half of the T3 land factories build heavy field guns, a third heavy tanks, and a sixth heavy anti-air carriers. T1 factories stop building combat units once the player has 300 units.
- Against Brood it takes its deposits 1.5 times faster than against the others.
- The network grows to the deposits nearest to it, then in a chain of hubs towards the enemy, one every 1,400 m from 5 minutes in. From 8 minutes in, engineers close loops where two places are close but far apart by rail. Extractors and hubs that have been cut off, and railway guns whose track has been destroyed under them, are joined up again first.
- It leaves 30 m clear round each structure of its base, where there is room, and round each turret at a hub or junction, so that every unit its factories build can walk out. A hub goes without a turret that has no room.
- From 10 minutes in, *flank hubs* go up 2,000 to 2,800 m to either side of the way to the enemy, beside the track if there is some within 1,500 m. Each side gets one, and a second further out where the starts are far apart or track comes near. The army can then board and leave the railway near the outer extractors.
- Turrets stand at the hubs nearest the enemy and at the junctions where most track meets.
- The army gathers at the furthest hub that is joined to home, at least 2,800 m from the enemy's start, and not held by the enemy; units that wait further back ride on to it. If the hub falls or is cut off, the army gathers at the one before. A wave from there holds at least a fifth of the land army, or 120 units if that is fewer, so that it arrives together. Aircraft still gather near home.
- Lattice has no shields, so anti-air posts and heavy anti-air carriers guard its commander, and those carriers join no wave. The guard grows from 1,100 mass at 11 minutes to 18,000 at 65, or to the mass of the enemy strike aircraft in sight if that is more, but takes at most a fifth of the army's mass. A little over half goes on 3 to 24 posts, the rest on at most 35 carriers. From 40 minutes the commander stops building and waits 350 m behind the base, among the posts.
- Against Bastion, from 15 minutes, the army strikes as Brood's does: it gathers at the outpost 3 km from the enemy start, or at the furthest hub if that is nearer to the enemy, and goes for the base once 40,000 mass waits there. While the strike lasts, groups of 12,800 follow.
- Against the others the army is led as Bastion's is. It rides wherever that is quicker. The AI limits its fighters and anti-air carriers by the number of enemy aircraft it sees.
- It builds railway guns from 20 minutes in, one at a time. While its mass store is at least 70% full, every T3 engineer drops its other work to build the next gun, and stays on it until a store falls below 20%. It moves each gun to the track nearest the objective, but no nearer to the objective than 1,200 m.
