# Units

Provisional values, chosen to fit the design decisions in [game-design.md](game-design.md). The source of truth is `crates/sim/src/unit_types.rs`, and `unit_types/lattice.rs` for Lattice. The tables below are Bastion's; [Lattice](#lattice) has its own at the end. Speed is in m/s and build time in seconds. Damage is per hit, or per tick for beams.

| Unit | Tier | Health | Speed | Mass | Energy | Build | Weapon: kind, range, damage, reload |
|---|---|---|---|---|---|---|---|
| Engineer | 1 | 150 | 9 | 50 | 400 | 8 | none |
| Scout | 1 | 80 | 18 | 20 | 160 | 4 | machine gun: direct, 80 m, 5, 0.5 s |
| Light tank | 1 | 300 | 11 | 60 | 480 | 10 | light cannon: direct, 140 m, 20, 1 s |
| Light artillery | 1 | 200 | 8 | 90 | 720 | 14 | howitzer: ballistic, 60–450 m, 75 (blast radius 16), 4 s |
| Mobile anti-air | 1 | 250 | 10 | 70 | 560 | 10 | autocannon: direct, air only, 220 m, 15 (blast radius 4), 0.5 s |
| Air scout | 1 | 60 | 150 | 30 | 600 | 6 | none |
| Interceptor | 1 | 250 | 120 | 80 | 1,200 | 12 | air cannons: direct, air only, 140 m, 20, 0.5 s |
| Light bomber | 1 | 350 | 80 | 140 | 2,000 | 18 | bomb: drop, 500 m, 250 (blast radius 15), 4 s |
| Engineer | 2 | 500 | 8 | 150 | 1,350 | 20 | none |
| Main battle tank | 2 | 1,400 | 9 | 200 | 1,800 | 30 | heavy cannon: direct, 170 m, 120, 1.5 s |
| Mobile missile launcher | 2 | 600 | 8 | 130 | 1,200 | 25 | missile: homing, 80–650 m, 150 (blast radius 4), 6 s |
| Mobile flak | 2 | 900 | 9 | 125 | 1,100 | 22 | flak: direct, air only, 280 m, 45 (blast radius 10), 1 s |
| Gunship | 2 | 900 | 50 | 300 | 3,500 | 35 | pulse laser: instant, 120 m, 30, 0.5 s |
| Transport | 2 | 1,200 | 60 | 180 | 2,500 | 30 | none |
| Engineer | 3 | 1,500 | 6 | 450 | 4,500 | 45 | none |
| Assault walker | 3 | 6,000 | 6 | 600 | 6,000 | 80 | siege cannon: direct, 220 m, 300 (blast radius 3), 2 s; heavy beam: instant, 160 m, 14 per tick for 10 ticks, 1 s |
| Mobile heavy artillery | 3 | 1,500 | 5 | 240 | 2,400 | 60 | howitzer: ballistic, 150–1,000 m, 420 (blast radius 32), 8 s |
| Heavy anti-air | 3 | 2,600 | 7 | 220 | 2,200 | 45 | SAM: homing, air only, 400 m, 160, 2 s |
| Sniper | 3 | 1,000 | 8 | 220 | 2,200 | 50 | rail rifle: direct, 450 m, 600, 20 s, shot speed 400 m/s |
| Air-superiority fighter | 3 | 1,800 | 140 | 200 | 4,000 | 40 | air-to-air missile: homing, air only, 300 m, 200, 2 s |
| Strategic bomber | 3 | 4,000 | 90 | 720 | 12,000 | 90 | heavy bomb: drop, 700 m, 2,500 (blast radius 30), 6 s |
| Heavy gunship | 3 | 5,000 | 40 | 880 | 10,000 | 90 | beam: instant, 150 m, 24 per tick for 10 ticks, 1.5 s |
| Siege walker | 4 | 260,000 | 4 | 20,000 | 200,000 | 500 | twin siege cannons: direct, 400 m, 36,000 (blast radius 10), 4 s; siege flak: direct, air only, 250 m, 60 (blast radius 12), 0.5 s |

The siege walker has a personal shield: pool 20,000, regen 100/s, 20 s recharge at 50%, no upkeep. Its build time is for one T3 engineer, because engineers build tier 4 units from a site.

The sniper sees 490 m, so it also spots for the artillery beside it, whose own vision is far shorter than its range. Its combat value per mass is below its tier's, because its range lets it kill before most targets can fire back.

A bomb's range is the distance at which the bomber picks a target; it releases when the predicted landing point is on the target.

## Flight

Fixed-wing aircraft never fly slower than half their top speed. They turn as fast as their sideways force allows, so the turn radius grows with the square of the speed, and they take the roll time to roll into their tightest turn. Hovering aircraft accelerate and brake in any direction, can stop, and turn to face at their yaw rate. Heights are above the terrain. Turn radii are at top speed and at the stall.

| Aircraft | Flight | Top speed | Stall | Sideways force | Speed change | Roll or yaw | Height | Turn radius |
|---|---|---|---|---|---|---|---|---|
| Air scout | fixed wing | 150 | 75 | 4 g | 25 m/s² | 0.4 s | 80 m | 573 / 143 m |
| Interceptor | fixed wing | 120 | 60 | 4 g | 25 m/s² | 0.4 s | 75 m | 367 / 92 m |
| Light bomber | fixed wing | 80 | 40 | 2 g | 10 m/s² | 0.7 s | 65 m | 326 / 82 m |
| Air-superiority fighter | fixed wing | 140 | 70 | 4 g | 25 m/s² | 0.4 s | 85 m | 499 / 125 m |
| Strategic bomber | fixed wing | 90 | 45 | 1.5 g | 8 m/s² | 0.9 s | 90 m | 550 / 138 m |
| Gunship | hover | 50 | 0 | — | 8 m/s² | 1.6 rad/s | 35 m | — |
| Transport | hover | 60 | 0 | — | 5 m/s² | 0.8 rad/s | 45 m | — |
| Heavy gunship | hover | 40 | 0 | — | 5 m/s² | 1.2 rad/s | 40 m | — |

Idle fixed-wing aircraft circle their post 300 m out at 60% of their top speed. Bombers make their runs at the stall. Hovering gunships hold at 60% of their weapon's range from their target.

Anti-air shots fly at least twice as fast as the fastest aircraft: autocannon and air cannons 450 m/s, flak 330 m/s, the anti-air turret's cannon 480 m/s; SAMs 300 m/s from vehicles and 320 m/s from turrets, air-to-air missiles 330 m/s.

The commander is unique per player and cannot be built: health 12,000, speed 8, mass 2,000, energy 20,000 (for wreck value), build rate 10, vision 400 m, cannon: direct, 200 m, 150, 1.2 s. It supplies +1 mass/s, +20 energy/s, and 500 mass and 5,000 energy of storage.

## Structures

Work is in seconds at build rate 1. For upgrades it is the time to upgrade from the tier below. The source of truth is `crates/sim/src/structure_types.rs`.

| Structure | Mass | Energy | Work (s) | Health | Effect |
|---|---|---|---|---|---|
| Mass extractor T1 / T2 / T3 | 50 / 600 / 2,000 | 500 / 6,000 / 20,000 | 10 / upgrade 60 / upgrade 120 | 600 / 1,500 / 3,500 | 2 / 5.7 / 10.8 mass/s |
| Energy generator T1 / T2 / T3 | 75 / 500 / 2,000 | 300 / 4,000 / 16,000 | 12 / 60 / 240 | 500 / 2,000 / 5,000 | 15 / 120 / 550 energy/s |
| Mass storage | 150 | 1,500 | 15 | — | +1,000 mass capacity |
| Energy storage | 120 | 1,200 | 15 | — | +8,000 energy capacity |
| Land factory T1 / T2 / T3 | 240 / 900 / 2,600 | 2,400 / 9,000 / 26,000 | 60 / upgrade 90 / upgrade 180 | 4,000 / 9,000 / 20,000 | |
| Air factory T1 / T2 / T3 | 260 / 1,000 / 2,800 | 2,600 / 10,000 / 28,000 | 60 / upgrade 90 / upgrade 180 | 3,500 / 8,000 / 18,000 | |
| Point defence T1 / T2 | 160 / 600 | 1,600 / 6,000 | 25 / 80 | 2,500 / 7,000 | direct, 300 / 380 m, 45 / 200 (blast radius 3), 1.2 / 2 s |
| Anti-air turret T1 / T2 | 120 / 450 | 1,200 / 4,500 | 20 / 60 | 1,500 / 4,500 | |
| Shield generator (T3) | 1,800 | 18,000 | 300 | 3,000 | 200 m bubble, pool 12,000, regen 60/s, 20 s recharge at 50%, 150 energy/s upkeep |
| Long-range artillery (T3) | 6,000 | 60,000 | 600 | 8,000 | ballistic, 800–12,000 m, 4,000 damage (blast radius 30), 15 s, fired at 45°, structures before units |
| Siege walker site (T3) | 20,000 | 200,000 | 3,000 | 20,000 | becomes a siege walker |

## Economy

- Engineers build at rate 1, 2.5 and 6 by tier. Factories build 1.5× faster per tier above the unit's tier.
- Reclaim yields 5 mass/s per unit of build rate.
- Repair heals 50 health/s per unit of build rate, at half the proportional build cost.
- A new construction site starts at 10% health. Turrets fire only when complete.
- Extractors snap to a deposit within 40 m. Engineers build from 15 m away.

## Vision and radar

Vision radius in metres. Units: T1 engineer 160, scout 450 (radar 700), light tank 180, light artillery 160, mobile anti-air 260, air scout 700, interceptor 300, light bomber 400. T2 engineer 180, main battle tank 220, missile launcher 200, flak 320, gunship 240, transport 240. T3 engineer 200, assault walker 260, heavy artillery 200, heavy anti-air 420, sniper 490, air-superiority fighter 400, strategic bomber 450, heavy gunship 280. Siege walker 420.

Structures: extractors 120 / 140 / 160, generators 120 / 150 / 180, storage 100, factories 200, point defence 340 / 420, anti-air 300 / 480, siege walker site 200.

| Radar | Health | Mass | Energy | Vision | Radar | Upkeep |
|---|---|---|---|---|---|---|
| T1 | 300 | 60 | 500 | 200 m | 1,500 m | 10 energy/s |
| T2 | 900 | 200 | 2,400 | 250 m | 3,000 m | 50 energy/s |
| T3 | 1,800 | 750 | 12,000 | 300 m | 6,000 m | 200 energy/s |

## Brood

Brood's own types, from `crates/sim/src/unit_types/brood.rs` and `structure_types/brood.rs`. [factions.md](factions.md) has the rules. A nest builds the T1 units. The higher ones are fused from the units named, in 5 s, or 20 s for the colossus, and their mass and energy are what went into them.

| Unit | Tier | Health | Speed | Mass | Energy | Build (s) or fused from | Weapon: kind, range, damage, reload |
|---|---|---|---|---|---|---|---|
| Drone | 1 | 100 | 11 | 35 | 280 | 6 | none |
| Gnat | 1 | 40 | 130 | 20 | 400 | 4 | none |
| Raider | 1 | 91 | 16 | 30 | 240 | 5 | shard gun: direct, 90 m, 4.5, 0.5 s |
| Spitter | 1 | 42 | 11 | 30 | 240 | 5 | light mortar: ballistic, 30–320 m, 16.2 (blast radius 10), 3 s |
| Needler | 1 | 72 | 14 | 30 | 240 | 5 | needle gun: direct, air only, 200 m, 3.2 (blast radius 4), 0.4 s |
| Wasp | 1 | 110 | 110 | 40 | 600 | 6 | air needles: direct, air only, 120 m, 7, 0.3 s |
| Stinger | 1 | 130 | 70 | 50 | 750 | 7 | strafing gun: direct, 90 m, 8, 0.5 s |
| Mauler | 2 | 520 | 13 | 120 | 960 | 4 raiders | heavy shard gun: direct, 110 m, 21, 0.5 s |
| Lobber | 2 | 260 | 10 | 120 | 960 | 4 spitters | mortar: ballistic, 50–480 m, 96 (blast radius 14), 4 s |
| Thorn | 2 | 405 | 12 | 120 | 960 | 4 needlers | thorn burst: direct, air only, 280 m, 39 (blast radius 10), 1 s |
| Hornet | 2 | 700 | 115 | 160 | 2,400 | 4 wasps | heavy air needles: direct, air only, 160 m, 29, 0.3 s |
| Locust | 2 | 900 | 65 | 200 | 3,000 | 4 stingers | heavy strafing gun: direct, 120 m, 31, 0.5 s |
| Ravager | 3 | 2,990 | 11 | 480 | 3,840 | 4 maulers | breaching gun: direct, 150 m, 205 (blast radius 3), 1 s |
| Bombard | 3 | 2,080 | 8 | 480 | 3,840 | 4 lobbers | heavy mortar: ballistic, 100–650 m, 410 (blast radius 20), 5 s |
| Colossus | 4 | 220,000 | 6 | 19,200 | 153,600 | 40 ravagers or bombards | claws: direct, 140 m, 8,600 (blast radius 14), 2 s; spine volley: homing, land and air, 300 m, 1,800 (blast radius 8), 1 s |

Every Brood aircraft hovers. The gnat cruises at 80 m, the wasp and hornet at 70 and 75 m, and the stinger and locust at 45 and 50 m. The colossus leaves 40 raiders when it dies.

| Structure | Mass | Energy | Work (s) | Health | Effect |
|---|---|---|---|---|---|
| Siphon T1 / T2 / T3 | 45 / 350 / 1,500 | 450 / 3,500 / 15,000 | 9 / upgrade 50 / upgrade 100 | 450 / 1,200 / 2,600 | 2.01 / 3.81 / 7.4 mass/s |
| Power cell T1 / T2 | 70 / 440 | 280 / 3,600 | 11 / upgrade 50 | 350 / 1,500 | 15 / 120 energy/s |
| Mass vat | 150 | 1,500 | 15 | 700 | +1,000 mass capacity |
| Energy vat | 120 | 1,200 | 15 | 700 | +8,000 energy capacity |
| Nest | 220 | 2,200 | 45 | 2,500 | builds T1 units; 0.4 mass/s if no older nest is within 150 m |
| Spine turret T1 / T2 | 120 / 380 | 1,200 / 3,800 | 18 / upgrade 40 | 1,600 / 5,000 | direct, 265 m, 26, 0.8 s / 350 m, 125 (blast radius 3), 1.5 s |
| Needle turret | 100 | 1,000 | 16 | 1,100 | direct, air only, 260 m, 15 (blast radius 4), 0.4 s |
| Feeler | 60 | 500 | 15 | 250 | radar 1,800 m, 15 energy/s upkeep |

Vision: drone 160, gnat 600, raider 170, spitter 160, needler 240, wasp 240, stinger 220, mauler 190, lobber 180, thorn 320, hornet 280, locust 240, ravager 220, bombard 200, colossus 260. Structures: siphons 120 / 140 / 160, power cells 120 / 150, vats 100, nest 200, spine turrets 305 / 390, needle turret 300, feeler 200.

## Lattice

The rules for rail, riding, assembly lines, and the railway gun are in [factions.md](factions.md). The source of truth is `lattice.rs` under `crates/sim/src/unit_types/` and `crates/sim/src/structure_types/`.

| Unit | Tier | Health | Speed | Mass | Energy | Build | Weapon: kind, range, damage, reload |
|---|---|---|---|---|---|---|---|
| Rail engineer | 1 | 140 | 9 | 45 | 360 | 8 | none |
| Outrider | 1 | 60 | 17 | 15 | 120 | 4 | none |
| Line tank | 1 | 240 | 10 | 48 | 380 | 8 | line cannon: direct, 130 m, 16, 1 s |
| Field gun | 1 | 160 | 8 | 72 | 580 | 11 | field gun: ballistic, 60–420 m, 60 (blast radius 15), 4 s |
| Anti-air carrier | 1 | 200 | 10 | 56 | 450 | 8 | AA gun: direct, air only, 210 m, 12 (blast radius 4), 0.5 s |
| Spotter plane | 1 | 50 | 140 | 26 | 520 | 6 | none |
| Fighter | 1 | 200 | 115 | 64 | 960 | 10 | fighter guns: direct, air only, 140 m, 16, 0.5 s |
| Rail engineer | 2 | 450 | 8 | 135 | 1,200 | 20 | none |
| Medium tank | 2 | 1,050 | 9 | 150 | 1,300 | 22 | medium cannon: direct, 165 m, 90, 1.5 s |
| Level bomber | 2 | 900 | 80 | 220 | 3,200 | 30 | stick of bombs: drop, 550 m, 400 (blast radius 18), 4 s |
| Rail engineer | 3 | 1,300 | 6 | 400 | 3,900 | 45 | none |
| Heavy tank | 3 | 4,100 | 7 | 400 | 3,800 | 55 | breech cannon: direct, 210 m, 300 (blast radius 3), 1.6 s |
| Heavy field gun | 3 | 1,100 | 5 | 180 | 1,750 | 45 | heavy gun: ballistic, 150–950 m, 315 (blast radius 30), 8 s |
| Heavy anti-air carrier | 3 | 2,000 | 7 | 165 | 1,600 | 34 | heavy AA gun: direct, air only, 400 m, 130 (blast radius 8), 2 s |
| Heavy fighter | 3 | 1,450 | 130 | 160 | 3,200 | 32 | heavy fighter guns: direct, air only, 180 m, 40, 0.5 s |
| Railway gun | 4 | 60,000 | 15 | 20,000 | 200,000 | 600 | rail cannon: slug, 3,000 m, 60,000 to all within 12 m of its line, 20 s |

The railway gun's build time is for one T3 engineer. A table test counts its slug as hitting 15 targets, at full damage, when it measures the gun's combat value: what it hits in a formation of 25 tanks.

All Lattice aircraft are fixed-wing. The fighters and the spotter plane turn at 4 g, change speed at 25 m/s², and roll in 0.4 s; the level bomber turns at 2 g, changes speed at 9 m/s², and rolls in 0.8 s. The spotter plane flies at 80 m, the fighter at 75 m, the heavy fighter at 85 m, and the level bomber at 70 m.

| Structure | Mass | Energy | Work (s) | Health | Effect |
|---|---|---|---|---|---|
| Rail hub | 200 | 2,000 | 40 | 3,000 | units board and get off here |
| Rail junction | 10 | 100 | 3 | 400 | links rail structures up to 200 m away |
| Rail extractor T1 / T2 / T3 | 45 / 560 / 1,900 | 450 / 5,600 / 19,000 | 9 / upgrade 60 / upgrade 120 | 550 / 1,400 / 3,200 | 2 / 6 / 13.8 mass/s while linked to a hub |
| Boiler T1 / T2 / T3 | 70 / 460 / 1,800 | 300 / 3,700 / 14,500 | 12 / 55 / 220 | 450 / 1,800 / 4,500 | 14 / 110 / 500 energy/s |
| Mass yard | 150 | 1,500 | 15 | — | +1,000 mass capacity |
| Energy yard | 120 | 1,200 | 15 | — | +8,000 energy capacity |
| Assembly works T1 / T2 / T3 (land) | 210 / 800 / 2,300 | 2,100 / 8,000 / 23,000 | 60 / upgrade 80 / upgrade 160 | 3,600 / 8,000 / 18,000 | |
| Aircraft works T1 / T2 / T3 (air) | 240 / 920 / 2,500 | 2,400 / 9,200 / 25,000 | 60 / upgrade 80 / upgrade 160 | 3,200 / 7,000 / 16,000 | |
| Gun post T1 / T2 | 130 / 480 | 1,300 / 4,800 | 20 / 65 | 2,000 / 5,600 | direct, 220 / 300 m, 32 / 140 (blast radius 3), 1 / 1.6 s |
| Anti-air post T1 / T2 | 100 / 360 | 1,000 / 3,600 | 16 / 50 | 1,200 / 3,600 | direct, air only, 250 / 420 m, 17 / 85 (blast radius 4 / 8), 0.5 / 1 s |
| Signal mast T1 / T2 / T3 | 60 / 190 / 700 | 500 / 2,300 / 11,000 | 15 / 40 / 120 | 280 / 800 / 1,600 | radar 1,400 / 2,800 / 5,600 m, upkeep 10 / 45 / 180 energy/s |
| Railway gun site (T3) | 20,000 | 200,000 | 3,600 | 20,000 | becomes a railway gun; stands within 60 m of own track |

Vision radius in metres. Units: rail engineers 160 / 180 / 200, outrider 420, line tank 175, field gun 160, anti-air carrier 250, spotter plane 650, fighter 280, medium tank 215, level bomber 400, heavy tank 250, heavy field gun 200, heavy anti-air carrier 420, heavy fighter 350, railway gun 400. Structures: rail hub 180, rail junction 60, extractors 120 / 140 / 160, boilers 120 / 150 / 180, storage 100, factories 200, gun posts 260 / 340, anti-air posts 290 / 450, signal masts 200 / 250 / 300.
