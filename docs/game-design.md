# Game design

The user makes the game-design decisions recorded here.

## Goals

- Macro play over unit micro.
- A continuous zoom out to a strategic view of the whole map.
- Large bases.
- Land and air units.
- Hundreds to thousands of units, with a strict performance budget.

## Decisions

- **Mode.** Single player against AI opponents. The client is a playable skirmish: the player controls one side against AI players. A spectator demo stays available.
- **Scale.** 8 players × 2,000 units, so 16,000 units in one match.
- **Economy.** Flow economy: building drains resources continuously at the builder's build rate.
- **Tech progression.** Tiers, held per factory. Each factory pays for its own upgrade, and stops producing while it upgrades.
- **No factory assist.** Engineers cannot speed up factory production. Production capacity scales with the number of upgraded factories.
- **Factory groups.** Several factories share one queue. Each queued item goes to the next idle factory of a high enough tier.
- **Co-building.** Several engineers can build one structure together, and their build rates add.
- **Movement domains.** Land and air only.
- **Weapons.** Physical projectiles that fly, can miss, and can hit terrain. Instant-hit weapons such as lasers exist alongside them.
- **Wreckage and reclaim.** Destroyed units leave wrecks holding part of their mass. Engineers reclaim wrecks, with area-reclaim and patrol-reclaim orders.
- **Maps.** 10 km to 40 km across.
- **Strategic view.** Zooming out can show the whole map at once.
- **Resources.** Mass and energy, as in Supreme Commander. Mass extractors sit on fixed deposits; energy generators go anywhere.
- **Intel.** Three levels per player: vision, radar and nothing. Radar shows an unidentified blip until vision identifies the unit. The strategic view draws own units, identified enemies and radar blips with different icons.
- **Win condition.** Each player has a commander unit, a strong builder and fighter. A player whose commander dies loses.
- **Factions.** One.
- **Storage.** Storage structures raise each player's mass and energy caps. There are no mass fabricators and no adjacency bonuses.
- **Radar targeting.** Artillery and missiles can fire at radar blips, with extra spread. Direct-fire units need vision.
- **Unit roster.** T1 keeps roles that stay useful late in a match: scouts, fast raiders, cheap anti-air and engineers. The unit cap counts every unit as 1, whatever its tier.
- **Match length.** A typical 8-player match on a 20 km map lasts about 45 minutes. Build times, costs and economy growth are tuned to this.
- **Roster size.** 4 to 5 land units and 2 to 3 air units per tier, so 18 to 24 units in all.
- **Tier efficiency.** Higher tiers give more combat value per unit of mass: about 1.3× for T2 and 1.7× for T3, relative to T1. Each upgrade then pays back its cost, and the unit cap pushes late armies upward. T1 stays useful through its roles.
- **T1 roster.** Land: engineer, scout, light tank, light artillery, mobile anti-air. Air: air scout, interceptor, light bomber. The commander is unique per player and outside the roster. Names are placeholders.
- **T2 roster.** Land: engineer, main battle tank, mobile missile launcher, mobile flak. Air: gunship, transport.
- **T3 roster.** Land: engineer, assault walker, mobile heavy artillery, heavy anti-air, sniper. Air: air-superiority fighter, strategic bomber, heavy gunship.
- **Ferry routes.** Transports can follow a ferry route, carrying units from a rally point to a destination repeatedly without further orders.
- **Map props.** None. Rocks and trees are scenery only, with no reclaim.
- **Strategic weapons.** Shield generators that project bubble shields to absorb projectiles, and long-range artillery structures. Both are T3. Shields stop bombs as well as shells.
- **AI opponents.** One AI personality first. It sees only what its own intel shows. Difficulty comes from resource multipliers and reaction delays. Distinct personalities (rusher, turtle, air-heavy) come later.
- **Defeat.** When a commander dies, all of that player's units and structures are destroyed, leaving wrecks. Destruction starts after a short delay and is spread randomly over a window, so the base does not vanish in one tick. Defaults: a 3 s delay, then a 10 s window.

- **Art style.** Clean sci-fi: simple low-poly models with hard edges, textured with panel lines, vents and light wear. Hulls are muted metal greys; the team colour is on trim, stripes and lights. Every unit and structure type has a distinct silhouette. Terrain blends grass, rock, dirt and snow by slope and height.
- **Animation.** Turrets turn to face their target. Walker legs and tank tracks do not animate.
- **Sound.** Procedurally generated sounds for shots, explosions, alerts and order acknowledgements.
- **Strategic icons.** As in Supreme Commander: the outer shape gives the general type, black markings inside give the exact type, and every icon has a black outline.
- **Line of fire.** Direct-fire and instant-hit weapons need a clear line through the terrain to pick, keep or fire at a target. Artillery, missiles and bombs fire over terrain.
- **Falling aircraft.** An aircraft that dies falls in an arc and leaves its wreck where it lands.
- **Return fire.** An idle unit that is hit moves to its attacker and fights it.
- **Queued orders.** Combat units take Shift-queued move and attack-move waypoints, as engineers take queued jobs.
- **Patrol and guard.** Combat units can patrol between points and fight what they meet, or guard a unit or structure and follow it.
- **Stop.** H drops a selection's orders; WASD keeps panning the camera.
- **Formation facing.** Right-dragging sets the direction a group faces at its goal.
- **Alerts.** A notice when the commander, the base or an extractor is under attack, with a key that moves the camera there.
- **Sound.** Procedurally generated sounds for shots, explosions, alerts and order acknowledgements.
- **Crash damage.** An aircraft that falls deals a small blast where it lands, to units of every side, scaled by the aircraft's size.
- **Not adopted.** Fire states and a minimap.
- **Artillery blasts.** An artillery shell's blast is wider than the spacing of a formation, so one shell hurts several massed units. Every enemy in the blast takes full damage, so shells hit less hard than a narrow blast would need to. Each blast shows a flash over the ground it covers, a ring of dust and a scorch that fades.

## Provisional

Design calls Claude made while the user was away, for review.

- **No friendly fire.** Direct hits pass through friendly units, and area damage hits enemy units only, with one exception: a crashing aircraft's blast hurts units of every side (see Crash damage and Crash blast).
- **Wreck value.** A wreck holds 80% of the unit's mass cost.
- **Orders.** *Move* fires at will while moving. *Attack-move* stops at weapon range to fight enemies met on the way, then continues. *Attack* targets one unit. *Stop* ends every order: queued waypoints, patrols, guarding and return fire.
- **Queued waypoints.** Shift queues move, attack-move and patrol waypoints after the current ones, up to 32. A group waits at each waypoint until all its members arrive, or 5 s after the first one does, then goes on to the next together.
- **Patrol.** Units go round their patrol points without end, and fight as on attack-move. A plain patrol runs between the group's centre and the point. A queued patrol point after other waypoints starts the loop at the last of them; another queued patrol point adds to the loop. A move queued after a patrol is ignored.
- **Guard.** Units guard one of their own side's units or structures. Land units stand in a ring round it and follow it; aircraft circle it. Every second they look for the nearest enemy unit their side detects within 300 m of it, and fight it as on attack-move. If none is near, they go after whatever hit it in the last 10 s, up to 600 m from it: the attacker if their side detects it, else the point the shot came from. When the threat is gone they go back to the ring. Guarding ends when the guarded unit or structure dies.
- **Return fire.** An idle unit that is hit and survives moves towards the point the shot came from, and attacks the shooter once its side detects it. Idle means no order, no engineer jobs and no target. It answers only shots from within 1,500 m, and only if it has a weapon that can hit the shooter. It gives up when it reaches the point without finding the shooter, when its attack ends, or 30 s after the time it needs to get there. Idle units hit by one shooter in the same tick answer together. Units on any order, guards included, do not turn back. Engineers and the commander never answer, so a commander is not drawn towards enemy guns.
- **Formation facing.** A right-drag sets the direction the formation faces at the goal. Without one, the formation faces the way the group travels, and at each queued waypoint the way from the last one.
- **Target choice.** A unit keeps its current target while it stays valid and in range; otherwise it picks the nearest enemy its weapons can hit.
- **Stall rule.** Each tick, for each resource, efficiency is the lesser of 1 and (stored + income) / demand. Every consumer progresses at the lower of the two efficiencies.
- **Build times.** A unit's build time is measured at a factory of its own tier; each tier above that builds it 1.5× faster. Engineers add build rates when co-building: T1 1×, T2 2.5×, T3 6× the T1 rate.
- **Match start.** Each player starts with its commander alone. The commander gives 500 mass and 5,000 energy of storage (full) and a base income of 1 mass/s and 20 energy/s, which stop when it dies.
- **Commander.** 12,000 health, speed 8 m/s (a little slower than an engineer), vision 400 m, a cannon (200 m, 150 damage, 1.2 s). It builds T1 structures at 10× a T1 engineer's rate.
- **Draws.** Players whose commanders die in the same tick fall together; if they are the last, the match is a draw. The result is final, even if the winner's commander dies afterwards.
- **Shields.** Radius 40 m, pool 12,000, regeneration 60/s, upkeep 150 energy/s. A dropped shield returns at half its pool after 20 s. A shield hit absorbs the whole shot with no blast, so units inside take no splash. Without energy the shield stays down.
- **Long-range artillery.** Range 12 km, minimum 800 m, 4,000 damage with a 30 m blast, one shot per 15 s. It costs 6,000 mass and 60,000 energy.
- **Extractors upgrade.** Mass extractors upgrade in place from T1 to T3, and stop producing while upgrading.
- **Repair.** Engineers repair units and structures, at a resource cost proportional to the health restored.
- **Structures.** Mass extractor, energy generator (T1, T2, T3), mass storage, energy storage, land factory, air factory, point defence (T1, T2) and anti-air turret (T1, T2). Engineers build structures up to their own tier.
- **Structure cap.** Structures do not count toward the 2,000-unit cap; each player may have up to 1,000 structures.
- **Vision and radar.** Every unit and structure has a vision radius, most a little beyond their direct-fire range. Scouts and air scouts see far, and the land scout carries a small radar. T1, T2 and T3 radar structures give increasing radar range at an energy upkeep.
- **Radar fire.** Artillery and missiles firing at radar-only targets use 3× their normal spread.
- **Attacking blips.** Players can order an attack on a radar blip. Artillery and missiles fire on it with radar spread; direct-fire units close in and fire once they see it, and the order goes on against the identified unit. If the player loses the target, off radar and out of vision, the attack ends and the units stop, as when a target dies; this applies to every attack order on a unit. A blip keeps its key while the unit lives, so a player can tell that a contact which left radar and came back is the same one.
- **Remembered structures.** An enemy structure once seen stays on the player's map as a ghost with its last-known type, position and health, until vision shows it changed or gone.
- **Crowds.** Moving units push a player's own idle units aside, out to the side of their path, and slide past other units. Units holding to fight count as idle. Enemy units push each other evenly, so a column cannot shove enemies out of its way.
- **Blocked targets.** A unit on an attack order whose target is blocked by terrain keeps moving until it has a clear line. Attack-move stops only for targets with a clear line. Turrets wait for a clear target.
- **Difficulty.** Easy: 0.8× income, 2 s reaction delay. Normal: 1.0×, 1 s. Hard: 1.5×, 0.5 s. The multiplier applies to commander and structure income, not to reclaim.
- **AI behaviour.** The AI sends waves from its rally point every 60 s once enough units wait (8 at first, up to 40), gathers them 1,200 m short of the objective, and attacks once 60% have arrived. Units queued in the crowd round the rally point count as waiting, and units fighting at the staging point count as arrived, so that a large army still leaves and a contested staging point still launches. Objectives are a seen enemy commander, else the nearest known enemy structure. From 15 minutes it may assault the enemy base instead, more often as the match goes on; in an assault its bombers and gunships fly straight for the enemy commander, or where it should be, and attack it once seen. One air scout watches the nearest enemy base from the nearest point clear of known anti-air, and goes round anti-air on a wide ring to reach it; the other air scouts avoid known anti-air. It also defends its base, guards with fighters, and raids economies with bombers and gunships. Late in the match it builds 2 shields and 2 long-range guns. Its extractors upgrade from 12 mass/s of income, and from 25 mass/s production holds back for a due extractor upgrade as it does for a factory upgrade. Once its air factories reach T2 it builds transports: 2 from 12 minutes, rising to 8 by 30 minutes. All but one of them shuttle units forward: an idle transport loads units waiting at the rally point that stand within 300 m of each other, at least 4 of its 8 slots, and sets them down at a drop-off point, where they go on to the staging point as other units do. The drop-off point is the staging point, or else the first point back from it towards the rally point, or 400 m to its side, that is at least 1.5 km from the rally point, on the player's side of the map (no further from its base than 0.8 times its distance from the nearest enemy start), at least 1 km from known enemy structures, and reached by a flight that keeps 150 m beyond the reach of known anti-air and 600 m beyond the reach of enemy fighters in vision. While no drop-off point is clear the transports wait near the rally point, and a transport whose flight or drop-off point is no longer safe sets its units down at the new drop-off point, else at the rally point, else where it is. The last idle transport carries engineers to deposits at least 1.5 km away on the same safe ground. It uses load and unload orders, not ferry routes: a ferry leaves its pick-up point 5 s after the last unit boards, and its transports set down spread round the point, so in trials most ferry trips carried 1 or 2 units. Engineers with nothing to build repair the nearest damaged structure, else help at the nearest site, however many already work there, else reclaim the nearest wreck within 3 km of the base, all within 2.5 km and away from armed enemies; with mass to spare they add long-range guns, up to 6. Over the first 20 minutes of a 2-player match on a 10 km map (seed 2), engineers are without a job 4% of the time, against 5% and 17% before; over six whole matches, 2 to 30%, against 4 to 47%. Matches between equal AI players still last too long. In normal-against-normal matches on a 10 km map, two of six seeds end within 120 minutes (seed 2 at 116 minutes, seed 6 at 107), and none within 90; without transports three ended within 120 (seed 1 at 95 minutes, seeds 3 and 4 at 117 and 106), and on seeds 7 to 12 three end with transports and two without, so 5 of 12 both ways. Before the M12 balance and AI changes three of six ended at 73 to 92 minutes, each because one AI's economy failed. In an 8-player match on a 20 km map, two players are out at 90 minutes, against one without transports. Over a 120-minute match each player's transports carry 180 to 1,050 units and it loses 0 to 23 transports, 1 in the median, so transports neither shorten nor lengthen matches. Setting units down at the staging point itself whenever 12 of the player's land units stood within 500 m of it ended none of the six seeds within 120 minutes. The attacker loses most units 1 to 2.5 km from the enemy base, because waves arrive piecemeal: a wave of about a minute's production strings out over 5 to 7 km, so at most 1 to 450 attackers are near the enemy base at once, against 300 to 900 defenders within 3 km. Artillery blasts on the dense crowds cause about 60% of the attackers' deaths, and about 70% of each army is T1. Return fire and point defences matter little. The enemy commander is in view in about 15% of samples, against none before, but is almost never hit. None of these changes ended more seeds within 90 or 120 minutes, and some ended fewer: a staging point at least 2.5 km from the enemy start, one group per assault, an assault on a plain move to the commander, waiting for an edge over the known defenders, a staging point on the flank, larger air strikes at the commander, lanes kept clear round factories, extractor upgrades before factory upgrades, and only top-tier factories building near the unit cap.
- **Icon shapes and markings.** Shapes: a diamond for land units, a triangle for other aircraft, an arrowhead for fighters, a broad wedge for bombers, a pentagon for gunships, a large hexagon for the commander, a square for structures and a wide rectangle for factories. Markings: a dot for direct fire, a dot on a bar for the sniper, a cross for artillery, an arrow for missiles, a chevron for anti-air, a hollow square for engineers, a ring with a dot for scouts and radar, a down-pointing triangle for bombs, two bars for transports, a diamond for mass, a bolt for energy, the same on a bar for storage, a hollow diamond or triangle for land or air factories, a dome for shields and a star for the commander. One to three bars below the shape give the tier. Every unit and structure type has its own icon, and every icon has the same size on screen.
- **Unit stats.** Every unit's health, speed, costs, build time and weapons are provisional values chosen to fit the tier-efficiency and match-length decisions. They are listed in [units.md](units.md). Energy constrains play as well as mass: land units and most structures cost about 10 energy per mass, aircraft 11 to 20, and a generator costs 3.6 to 5 mass per energy/s of output (T1 15, T2 120 and T3 550 energy/s), so power takes a real share of the mass income. T1 generators cost only 300 energy, so that a player out of energy can build its way out. In 2-player AI matches on a 10 km map over six seeds, energy now runs short 0 to 19% and its store is full 31 to 51% of the first 30 minutes, against 2 to 17% and 52 to 78% before; mass runs short 64 to 84% of that time, as before.
- **Key bindings.** As listed in [controls.md](controls.md). Control groups use Ctrl, Shift and the digits, and hold structures as well as units; a second press of a group's digit centres the camera on it. Camera bookmarks use Alt with the digits, since F1 to F4 are taken. C centres on the commander, F on the selection, J on the last alert, comma picks idle engineers and `?` shows the keys.
- **Halt and cancel.** H stops units and also halts selected structures: a finished structure drops its upgrade, or the unit its factory is building. Cancelling an unfinished site, which removes it, has its own keys (Delete or Backspace), so H never removes a structure.
- **Select by type.** A double-click or Ctrl-click on a unit selects every unit of its type and owner on screen.
- **Idle engineers.** An engineer is idle when it has no jobs and is standing still; the commander is not counted. Comma goes through them one at a time, centring the camera; Shift and comma selects them all.
- **Notices.** The status line names each finished structure and done upgrade, and each unit that leaves a factory ("2 units ready" for several in one tick). Unit notices are the least urgent and give way to the others.
- **Alerts.** Three kinds: the commander, any other structure (the base) and an extractor. Each kind alerts at most once per 8 s of game time. Losing other units raises none, since armies fight all the time.
- **Order markers.** A ring that shrinks onto the point over 0.9 s: green for a move, amber for an attack-move, red with a cross for an attack, cyan for a build, teal for a repair, orange for a reclaim, white for a rally point, lime for a load, yellow for an unload and pink for a ferry. An alert pulses red for 3 s where the hit was.
- **Transport capacity.** A transport has 8 slots. Small land units (up to 5 m radius: the T1 and T2 engineers, scout, light tank, light artillery and mobile anti-air) take 1, medium ones (up to 8 m: the main battle tank, missile launcher, mobile flak, T3 engineer, heavy anti-air and sniper) take 2, and large ones (up to 10 m: the mobile heavy artillery) take 4. The assault walker and the commander cannot board.
- **Loading.** Units ordered to board walk together to their centre and wait; the transport flies there, sets down, and takes them on. It leaves once full, once all have boarded, or 30 s after it set down or a unit last boarded. Units that do not fit are left out of the order. Carried units cannot be seen, hit or ordered, and still count toward the unit cap.
- **Unloading.** The transport sets down at the point and puts every passenger down round it at once, on ground each can reach from the point.
- **Losing a transport.** Its passengers die with it. In flight each falls on an arc of its own from where the transport died and leaves its wreck where it lands, so the cargo is scattered; on the ground the wrecks are left round the hull.
- **Ferry routes.** A ferrying transport waits at the pick-up point for units sent to it, takes them on, and leaves once full or 5 s after the last unit boarded. It sets them down at the drop-off and flies back, without end, until given another order. Several transports can share a route. A factory whose rally point is within 50 m of a ferry's pick-up point sends new units to the ferry.
- **Transport orders.** Right-click an own transport with land units selected to load them, or to send them to its ferry if it has one. Right-click the ground with loaded transports selected to unload there; a right-drag moves them without unloading. U unloads at the next point, E sets a ferry route with two right-clicks, and Shift queues loads and unloads. A transport given any other order drops its jobs and keeps its cargo.
- **Range rings.** Selected units and structures show a ring for each weapon's range, red for weapons that hit the ground and blue for anti-air, and a fainter ring for a minimum range. Units massed together share rings. A selection of more than 8 units gets fewer, fainter rings, so they do not cover the screen. Bombers get none.
- **Spectator clock.** Spectating, the top bar ends with a row of its own for the match clock, the game speed and a paused marker.
- **Sound mix.** Each weapon kind has its own shot sound (light and heavy cannon, anti-air, artillery, long-range gun, missile, bomb, beam). Blasts have three sizes, and unit deaths, structure deaths and shield hits have sounds of their own. Combat sounds are heard only where the viewpoint sees, or from the player's own shots, fade with distance from the camera, pan left and right, and are quieter and fewer at strategic zoom. Orders are acknowledged with a short chime for move, attack or build, finished structures, upgrades and new units chime, and under-attack alerts sound an alarm. M turns sound off and on, and PageUp and PageDown change the master volume, 70% at start.
- **Demo start.** The spectator demo starts 35 minutes into its match, when both sides have shields and long-range guns and their armies meet in the middle of the map.
- **Crash blast.** A crashing aircraft's blast reaches 1.5 times its footprint radius and deals a tenth of its full health to every unit, of any side, whose footprint it touches: 6 damage over 6 m for an air scout, 25 over 7.5 m for an interceptor, 120 over 15 m for a transport, 400 over 18 m for a strategic bomber and 500 over 16.5 m for a heavy gunship. Every unit in the blast takes the full amount, as with artillery. It hurts land units and aircraft on or near the ground, not structures, and shields do not stop it. A transport's passengers fall with it but deal no blast. A crash has no shooter, so no unit answers it and no guard responds.

## Open

- Costs, speeds and weapon stats for every unit.
- Maps: hand-made, generated, or both.
- Control scheme and UI layout.

## Future work

- Experimental units: a fourth tier of very large units built by engineers.
- Naval, hover and amphibious units.
- More factions.
- Nukes and anti-nuke defences.
- More AI personalities.
