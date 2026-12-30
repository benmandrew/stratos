# Game design

The user makes the game-design decisions recorded here. Earlier wording and the measurements behind each call are in this file's git history, up to `4b5e486`.

## Goals

- Macro play over unit micro.
- A continuous zoom out to a strategic view of the whole map.
- Large bases.
- Land and air units.
- Hundreds to thousands of units, with a strict performance budget.

## Decisions

### Match

- **Mode.** Single player against AI opponents. Starting the client with no options starts a skirmish against one AI player. A spectator demo stays available (`client dev view`).
- **Scale.** 8 players × 2,000 units.
- **Match length.** About 45 minutes for 8 players on a 20 km map. Build times, costs, and economy growth are tuned to this.
- **Win condition.** Each player has a commander, a strong builder and fighter. A player whose commander dies loses.
- **Defeat.** All of the player's units and structures are then destroyed, leaving wrecks: after a 3 s delay, spread randomly over 10 s.
- **Maps.** 10 km to 40 km across. Open ground with a few large plateaus, which ramps lead onto, and the same ground for every player. Wide lanes join the bases. Rocks and trees are scenery only, with no reclaim.
- **AI opponents.** One personality first. It sees only what its own intel shows. Difficulty comes from resource multipliers and reaction delays.

### Economy and building

- **Resources.** Mass and energy, as in Supreme Commander. Mass extractors sit on fixed deposits; energy generators go anywhere.
- **Flow economy.** Building drains resources continuously at the builder's build rate.
- **Storage.** Storage structures raise the caps. There are no mass fabricators and no adjacency bonuses.
- **Tech progression.** Tiers, held per factory. Each factory pays for its own upgrade, and stops producing while it upgrades.
- **No factory assist.** Engineers cannot speed up factories. Capacity scales with the number of upgraded factories.
- **Factory groups.** Several factories share one queue. Each item goes to the next idle factory of a high enough tier.
- **Co-building.** Several engineers can build one structure, and their build rates add.
- **Wreckage and reclaim.** Destroyed units leave wrecks holding part of their mass. Engineers reclaim them, with area-reclaim and patrol-reclaim orders.

### Factions and units

- **Factions.** Three: Bastion, the industrial fortress; Brood, self-replicating machines that spread nests and fuse units into higher tiers; and Lattice, a logistics empire of rail lines and assembly lines. Counters are soft: Lattice over Bastion, Brood over Lattice, and Bastion over Brood, each aiming at 45 to 55% wins. [factions.md](factions.md) holds the rules.
- **Experimental units.** A fourth tier at about 20,000 mass, one per faction: Bastion's siege walker, Brood's colossus, and Lattice's railway gun. Engineers build them in the open; the colossus is fused.
- **Movement domains.** Land and air only.
- **Roster size.** 4 to 5 land units and 2 to 3 air units per tier for Bastion. Brood and Lattice have about 12 units each, plus an experimental. [units.md](units.md) lists the agreed roster; names are placeholders.
- **Tier efficiency.** Combat value per mass is about 1.3× T1's at T2 and 1.7× at T3, so upgrades pay back and the unit cap pushes late armies upward.
- **Faction tiers.** Brood units reach higher tiers by fusing in the field. Lattice keeps factory tiers, as Bastion does.
- **T1 roles.** T1 stays useful late through its roles: scouts, fast raiders, cheap anti-air, and engineers.
- **Unit cap.** Every unit counts as 1, whatever its tier.

### Combat

- **Weapons.** Physical projectiles that fly, can miss, and can hit terrain, alongside instant-hit weapons such as lasers.
- **Line of fire.** Direct-fire and instant-hit weapons need a clear line through the terrain. Artillery, missiles, and bombs fire over it.
- **Intel.** Three levels per player: vision, radar, and nothing. Radar shows an unidentified blip until vision identifies the unit.
- **Radar targeting.** Artillery and missiles can fire at blips, with extra spread. Direct-fire units need vision.
- **Shields.** T3 generators project a bubble 200 m in radius, which stops shells and bombs. Every shot from an enemy aircraft inside the bubble hits it. Enemy land units under the bubble fire freely.
- **Long-range artillery.** A T3 structure. It fires at 45°, so shells take 13 s to 800 m and 49 s to 12 km. It picks the nearest enemy structure in range, and a unit only when there is none. Mobile artillery keeps its lower arc.
- **Artillery blasts.** Wider than the spacing of a formation, and every enemy in the blast takes full damage, so shells hit less hard. Each blast shows a flash over the ground it covers, a ring of dust, and a scorch that fades.
- **Point defence.** Reaches much further than tanks do, in every faction.
- **Flight.** Aircraft fly with momentum. Scouts, fighters, and bombers are fixed-wing: they keep moving and turn on a radius set by a sideways force, 4 g for scouts and fighters and 2 g for bombers. Gunships and transports hover and can stop. Aircraft bank into turns and leave engine trails.
- **Falling aircraft.** An aircraft that dies falls in an arc, leaves its wreck where it lands, and deals a small blast there to units of every side, scaled by its size.

### Orders

- **Queued orders.** Combat units take Shift-queued move and attack-move waypoints.
- **Patrol and guard.** Combat units can patrol between points and fight what they meet, or guard a unit or structure and follow it.
- **Return fire.** An idle unit that is hit moves to its attacker and fights it.
- **Stop.** H drops a selection's orders; WASD keeps panning.
- **Formation facing.** Right-dragging sets the direction a group faces at its goal.
- **Marching in formation.** Land groups on an attack-move or patrol of 1.2 km or more, the player's included, march as a block with direct fire in front, and the front waits for the tail. On a shorter one everyone closes in at once. A plain move stays loose and fast.
- **Withdrawal.** Only the AI takes units out of a losing fight. The player's units always hold their orders.
- **Ferry routes.** Transports can carry units from a rally point to a destination repeatedly without further orders.
- **Alerts.** A notice when the commander, the base, or an extractor is under attack, with a key that moves the camera there.
- **Not adopted.** Fire states and a minimap.

### Look and sound

- **Strategic view.** Zooming out can show the whole map at once. Own units, identified enemies, and blips have different icons.
- **Strategic icons.** As in Supreme Commander: the outer shape gives the general type, black markings inside give the exact type, and every icon has a black outline.
- **Art style.** Clean sci-fi: low-poly models, with curved and concave forms as well as hard edges, panel lines, vents, and light wear. Hulls are muted metal greys; the team colour is on trim, stripes, and lights. Every type has a distinct silhouette. Terrain blends grass, rock, dirt, and snow by slope and height.
- **Animation.** Turrets turn to their target. Walker legs step and tracks run as the unit moves.
- **Faction looks.** The player's colour alone gives hue, so a faction shows in its shapes and in how light its hull is. Higher tiers show too. Strategic icons carry no faction mark.
  - *Bastion* is mid grey: hard slabs with cast, rounded turrets, broad team stripes, heavy tracks, and walkers that dip as each foot lands. Higher tiers have thicker armour and bigger guns.
  - *Brood* is near black with a bronze tint: many-legged machines built from one part, a six-sided cell of bolted, faceted armour with a glowing core. Limbs are straight beams with drum joints and steel rams, and tools are cutters and grabs. The team colour is the light of the cores and gaps. Nothing looks grown: no scales, spines, or curved limbs. A fused machine is a honeycomb of cells, more of them the more machines are in it.
  - *Lattice* is a warm off-white: clean modules with rounded corners on open trusses and arches, whole modules in team colour, on wheels and bogies. Higher tiers join more of the same module.
- **Sound.** Procedurally generated sounds for shots, explosions, alerts, and order acknowledgements.

## Provisional

Design calls Claude made while the user was away, for review. Those on the factions are in [factions.md](factions.md), under "Provisional rules". Every unit's and structure's values are provisional too, and are in [units.md](units.md).

### Match and economy

- **Match start.** Each player starts with its commander alone. It gives 500 mass and 5,000 energy of storage (full), and 1 mass/s and 20 energy/s, which stop when it dies.
- **Commander.** 12,000 health, 8 m/s, vision 400 m, and a cannon (200 m, 150 damage, 1.2 s). It builds T1 structures at 10× a T1 engineer's rate.
- **Draws.** Players whose commanders die in the same tick fall together; if they are the last, the match is a draw. The result is final.
- **Difficulty.** Easy: 0.8× income, 2 s reaction delay. Normal: 1.0×, 1 s. Hard: 1.5×, 0.5 s. The multiplier applies to commander and structure income, not to reclaim.
- **Stall rule.** Efficiency per resource is the lesser of 1 and (stored + income) / demand. Every consumer progresses at the lower of the two.
- **Build times.** Measured at a factory of the unit's own tier; each tier above builds it 1.5× faster. Engineers' rates are T1 1×, T2 2.5×, and T3 6×.
- **Energy.** Land units and most structures cost about 10 energy per mass, and aircraft 11 to 20, so power takes a real share of mass income. T1 generators cost little energy, so that a player out of energy can build its way out.
- **Structures.** Engineers build structures up to their own tier. Extractors upgrade in place from T1 to T3, and stop producing while they do. Each player may have up to 1,000 structures, which do not count toward the unit cap.
- **Wreck value.** 80% of the unit's mass cost.
- **Repair.** Engineers repair units and structures, at a cost proportional to the health restored.

### Combat

- **No friendly fire.** Direct hits pass through friendly units, and area damage hits enemies only, except a crashing aircraft's blast.
- **Target choice.** A unit keeps its target while it stays valid and in range; otherwise it picks the nearest enemy its weapons can hit.
- **Blocked targets.** A unit on an attack order keeps moving until it has a clear line. Attack-move stops only for targets with a clear line.
- **Shields.** Pool 12,000, regeneration 60/s, and upkeep 150 energy/s. A dropped shield returns at half its pool after 20 s. A hit absorbs the whole shot with no blast. Without energy the shield stays down.
- **Long-range artillery.** Range 800 m to 12 km, 4,000 damage with a 30 m blast, one shot per 15 s, for 6,000 mass and 60,000 energy.
- **Point defence ranges.** T1 and T2 reach 300 and 380 m for Bastion, 265 and 350 m for Brood, and 220 and 300 m for Lattice. Every tank and the assault walker are outranged. Artillery, the sniper, and the siege walker outrange T2, and Brood's spitter outranges T1 and both of Lattice's gun posts.
- **Sniper.** 450 m, 600 damage, a 20 s reload, and 1,000 health. A stronger one beat light tanks, battle tanks, and assault walkers at equal mass without a loss. It keeps the longest direct-fire range of any factory-built unit, beats assault walkers by more than 3 to 1, and loses to mixed armies.
- **Vision and radar.** Most units see a little beyond their direct-fire range. Scouts see far, and the land scout carries a small radar. Radar structures cost energy upkeep.
- **Radar fire.** 3× the normal spread at radar-only targets.
- **Attacking blips.** Artillery and missiles fire on a blip; direct-fire units close in and fire once they see it. An attack order on any unit ends if the player loses the target, off radar and out of vision. A blip keeps its key while the unit lives, so a contact that returns is known to be the same one.
- **Remembered structures.** An enemy structure once seen stays on the map as a ghost with its last-known state, until vision shows it changed or gone.
- **Experimentals.** About 2× T1's combat value per mass.
- **Crash blast.** Reaches 1.5 times the aircraft's footprint radius and deals a tenth of its full health to every unit it touches. It does not hurt structures, and shields do not stop it. A transport's passengers deal none. No unit answers it.
- **Tanks in a fight.** A tank or walker faces its target and drives 3 m to and fro between shots. Artillery and tier 4 units stand still.

### Orders and movement

- **Orders.** *Move* fires at will while moving. *Attack-move* stops at weapon range to fight enemies met on the way, then continues. *Attack* targets one unit. *Stop* ends every order.
- **Queued waypoints.** Up to 32. A group waits at each until all its members arrive, or 5 s after the first, then goes on together.
- **Patrol.** Units go round their points without end, and fight as on attack-move. A plain patrol runs between the group's centre and the point. A queued patrol point starts the loop at the last waypoint; another adds to it. A move queued after a patrol is ignored.
- **Guard.** Land units stand in a ring round what they guard; aircraft circle it. They fight the nearest detected enemy within 300 m, else go after whatever hit it in the last 10 s, up to 600 m away, then go back. Guarding ends when what they guard dies.
- **Return fire.** Idle means no order, no engineer jobs, and no target. An idle unit moves towards the point the shot came from, and attacks the shooter once detected. It answers only shots from within 1,500 m that its weapon can answer. It gives up at the point, when its attack ends, or 30 s after the time it needs to get there. Engineers and the commander never answer.
- **Formation facing.** Without a right-drag, a formation faces the way it travels.
- **Crowds.** Moving units push their own side's idle units aside and slide past others. Units holding to fight, or waiting at their place in a block, count as idle. Enemy units push each other evenly, so a column cannot shove enemies away.
- **March pace.** The front of a block slows to no less than 80% of its speed to wait for the tail.
- **Aircraft on attack-move.** On an attack-move, patrol, or guard, armed aircraft fight enemies they see until these die or are lost. They break off 15 s of flight from where they left their route, or 600 m from what they guard. A group shares its targets out. On a plain move they fire at will and do not turn.
- **Flight details.** Fixed-wing aircraft fly no slower than half their top speed, and circle their post 300 m out. Fighters fly through their target and on for 1.2 turn radii, at least 200 m. Bombers make their runs at the stall. Gunships hold at 60% of their weapon's range, circling. Each type has its own height, 35 to 90 m. Fast aircraft circle the slow ones of their group. The strategic bomber turns at 1.5 g. Anti-air shots fly at least twice as fast as the fastest aircraft.

### Transports

- **Capacity.** 8 slots. Land units take 1 (up to 5 m radius), 2 (up to 8 m), or 4 (up to 10 m). The assault walker and the commander cannot board.
- **Loading.** Units walk together to their centre and wait there. The transport leaves once full, once all have boarded, or 30 s after the last boarded. Units that do not fit are left out. Carried units cannot be seen, hit, or ordered, and still count toward the unit cap.
- **Unloading.** Every passenger is put down round the point at once, on ground each can reach from it.
- **Loss.** Passengers die with their transport. In flight each falls on an arc of its own; on the ground the wrecks lie round the hull.
- **Ferry routes.** A transport waits at the pick-up point, leaves once full or 5 s after the last unit boarded, and repeats until given another order. Several can share a route. A factory whose rally point is within 50 m of the pick-up point sends new units to the ferry.
- **Transport orders.** As in [controls.md](controls.md). Any other order drops a transport's jobs and keeps its cargo.

### AI

- **Waves.** Sent from the rally point every 60 s once enough units wait (8 at first, up to 40). They gather 1,200 m short of the objective, and attack once 60% have arrived. Objectives are a seen enemy commander, else the nearest known enemy structure. From 15 minutes it may assault the enemy base, more often as the match goes on.
- **Judgement.** It attacks once gathered and at least 1.1 times as strong as the enemies it knows of round the objective. Every 3 minutes it takes worse odds, down to 0.7, and with 150 units any odds. It pulls units out of a field fight against more than 1.6 times their strength, but not near its own base, near a seen enemy commander, or for tier 4 units. Fewer than 8 idle units join the others at the staging point if within about 1,200 m, else go back for the next wave.
- **Fronts.** From 60 units, 28% of an assault goes round 900 m to the side with fewer known enemies. With 4 or more artillery pieces, 20 units, and sight of a structure, the artillery fires first while the rest waits 600 m out, and they go in at the next half minute. A target less than 2.2 km from the rally point is attacked at once. If nothing sees the objective, a land scout goes to look.
- **Bomber raids.** Bastion's and Lattice's AI save up bombers and gunships, and send them with half their fighters straight for the enemy commander. A raid needs 24 aircraft and 8 more for each 3 minutes, up to 200. Without the land army near the enemy it needs twice that, up to 200, or 350 for Bastion against Lattice. Saved aircraft defend the base, and all go for an enemy commander in sight. Brood's AI strikes at economies with 3 to 10.
- **Scouting.** One air scout watches the nearest enemy base from clear of known anti-air; the others avoid anti-air too.
- **Economy.** Extractors upgrade from 12 mass/s of income, which for Bastion and Lattice also pays for the work without waiting for mass in store. From 25 mass/s production holds back for a due upgrade. Late in the match it builds 2 shields and 2 long-range guns, and up to 6 guns with mass to spare. Idle engineers repair, help at a site, or reclaim, within 2.5 km of the base (3 km for wrecks) and away from armed enemies.
- **Transports.** From T2 air factories it builds 2 from 12 minutes, up to 8 by 30 minutes. They shuttle units from the rally point to a drop-off point near the staging point that is clear of known anti-air, enemy fighters, and structures. The last idle one carries engineers to far deposits. It uses load and unload orders, because most of its ferry trips carried only 1 or 2 units.
- **Siege walkers.** One at a time, from 60 mass/s and 600 energy/s, when its stores are full or its army is near the unit cap. Work stops while either store is under a fifth full, unless near the cap.
- **Tried without success.** None of these ended more matches: a staging point 2.5 km out or on the flank, one group per assault, a plain move to the commander, waiting for an edge over known defenders, extractor upgrades before factory upgrades, and only top-tier factories building near the cap.

### Interface

- **Key bindings.** As in [controls.md](controls.md). Control groups hold structures as well as units. Camera bookmarks use Alt with the digits, since F1 to F4 are taken.
- **Halt and cancel.** H stops units and halts selected structures: a finished one drops its upgrade or the unit in production. Only Delete or Backspace removes an unfinished site.
- **Select by type.** A double-click or Ctrl-click selects every unit of that type and owner on screen.
- **Idle engineers.** Those with no jobs that stand still; the commander is not counted. Comma steps through them, and Shift and comma selects all.
- **Notices.** The status line names each finished structure, done upgrade, and unit that leaves a factory. Unit notices are the least urgent.
- **Alerts.** Three kinds: the commander, any other structure, and an extractor, each at most once per 8 s of game time. Losing other units raises none.
- **Order markers.** A ring that shrinks onto the point over 0.9 s: green for a move, amber for an attack-move, red with a cross for an attack, cyan for a build, teal for a repair, orange for a reclaim, white for a rally point, lime for a load, yellow for an unload, and pink for a ferry. An alert pulses red for 3 s.
- **Range rings.** Red for weapons that hit the ground, blue for anti-air, and fainter for a minimum range. Massed units share rings, and a selection of more than 8 gets fewer, fainter ones. Bombers get none.
- **Interface detail.** The screen shows what a player acts on; tooltips, the key help, and the F4 debug HUD hold the rest.
  - The top bar shows each resource's store, income, and spending, then the unit count, idle engineers, clock, and frame rate. The structure count shows from 90% of its cap, and efficiency only in the stall warning. It does not list the opponents.
  - The selection panel is hidden while nothing is selected. Buttons carry only the type's name and the count queued.
  - A hint says what to click while an order key waits.
  - F4 steps through off, a summary per player, and detail. Spectating starts with the summary, play with it off.
- **Spectator clock.** The top bar gets a row with the viewpoint, clock, game speed, paused marker, and frame rate.
- **Demo start.** 35 minutes into its match, when both sides have shields and long-range guns.

### Look and sound

- **Icon shapes.** A diamond for land units, a triangle for other aircraft, an arrowhead for fighters, a broad wedge for bombers, a pentagon for gunships, a large hexagon for the commander, a square for structures, and a wide rectangle for factories.
- **Icon markings.** A dot for direct fire, a dot on a bar for the sniper, a cross for artillery, an arrow for missiles, a chevron for anti-air, a hollow square for engineers, a ring with a dot for scouts and radar, a down-pointing triangle for bombs, two bars for transports, a diamond for mass, a bolt for energy, the same on a bar for storage, a hollow diamond or triangle for land or air factories, a dome for shields, and a star for the commander. One to four bars below give the tier. Every icon has the same size on screen.
- **Sound mix.** Each weapon kind has its own shot sound, blasts have three sizes, and deaths and shield hits have their own. Combat is heard only where the viewpoint sees, or from the player's own shots; it fades and pans, and is quieter at strategic zoom. Orders, finished work, and alerts have interface sounds. Master volume starts at 70%.
- **Marks of battle.** Track marks fade over 45 s, and moving land units raise dust. Wrecks burn for 12 s and throw debris; large ones send up a column of smoke for up to 100 s. Guns recoil and vehicles rock. None of it affects play or hides what a player may see.
- **Light and weather.** A warm sun in the south-west, 30° above the horizon. Cloud shadows take up to half the sun's light. Valley fog is at most 24% thick, so it never hides units, and haze at most 32%. Glowing parts have a faint halo. None of it changes through a match or affects play.

## Open

- Costs, speeds, and weapon stats for every unit.
- Maps: hand-made, generated, or both.
- Control scheme and UI layout.

## Future work

- Naval, hover, and amphibious units.
- A mobile rail hub, the Railhead, as Lattice's second experimental.
- Nukes and anti-nuke defences.
- More AI personalities, such as rusher, turtle, and air-heavy.
