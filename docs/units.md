# Units

Provisional values, chosen to fit the design decisions in [game-design.md](game-design.md). The source of truth is `crates/sim/src/unit_types.rs`. Speed is in m/s and build time in seconds. Damage is per hit, or per tick for beams.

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
| Sniper | 3 | 1,500 | 8 | 220 | 2,200 | 50 | rail rifle: direct, 600 m, 900, 6 s, shot speed 400 m/s |
| Air-superiority fighter | 3 | 1,800 | 140 | 200 | 4,000 | 40 | air-to-air missile: homing, air only, 300 m, 200, 2 s |
| Strategic bomber | 3 | 4,000 | 90 | 720 | 12,000 | 90 | heavy bomb: drop, 700 m, 2,500 (blast radius 30), 6 s |
| Heavy gunship | 3 | 5,000 | 40 | 880 | 10,000 | 90 | beam: instant, 150 m, 24 per tick for 10 ticks, 1.5 s |
| Siege walker | 4 | 260,000 | 4 | 20,000 | 200,000 | 500 | twin siege cannons: direct, 400 m, 36,000 (blast radius 10), 4 s; siege flak: direct, air only, 250 m, 60 (blast radius 12), 0.5 s |

The siege walker has a personal shield: pool 20,000, regen 100/s, 20 s recharge at 50%, no upkeep. Its build time is for one T3 engineer, because engineers build tier 4 units from a site.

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
| Mass extractor T1 / T2 / T3 | 50 / 600 / 2,000 | 500 / 6,000 / 20,000 | 10 / upgrade 60 / upgrade 120 | 600 / 1,500 / 3,500 | 2 / 6 / 18 mass/s |
| Energy generator T1 / T2 / T3 | 75 / 500 / 2,000 | 300 / 4,000 / 16,000 | 12 / 60 / 240 | 500 / 2,000 / 5,000 | 15 / 120 / 550 energy/s |
| Mass storage | 150 | 1,500 | 15 | — | +1,000 mass capacity |
| Energy storage | 120 | 1,200 | 15 | — | +8,000 energy capacity |
| Land factory T1 / T2 / T3 | 240 / 900 / 2,600 | 2,400 / 9,000 / 26,000 | 60 / upgrade 90 / upgrade 180 | 4,000 / 9,000 / 20,000 | |
| Air factory T1 / T2 / T3 | 260 / 1,000 / 2,800 | 2,600 / 10,000 / 28,000 | 60 / upgrade 90 / upgrade 180 | 3,500 / 8,000 / 18,000 | |
| Point defence T1 / T2 | 160 / 600 | 1,600 / 6,000 | 25 / 80 | 2,500 / 7,000 | |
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

Vision radius in metres. Units: T1 engineer 160, scout 450 (radar 700), light tank 180, light artillery 160, mobile anti-air 260, air scout 700, interceptor 300, light bomber 400. T2 engineer 180, main battle tank 220, missile launcher 200, flak 320, gunship 240, transport 240. T3 engineer 200, assault walker 260, heavy artillery 200, heavy anti-air 420, sniper 640, air-superiority fighter 400, strategic bomber 450, heavy gunship 280. Siege walker 420.

Structures: extractors 120 / 140 / 160, generators 120 / 150 / 180, storage 100, factories 200, point defence 210 / 270, anti-air 300 / 480, siege walker site 200.

| Radar | Health | Mass | Energy | Vision | Radar | Upkeep |
|---|---|---|---|---|---|---|
| T1 | 300 | 60 | 500 | 200 m | 1,500 m | 10 energy/s |
| T2 | 900 | 200 | 2,400 | 250 m | 3,000 m | 50 energy/s |
| T3 | 1,800 | 750 | 12,000 | 300 m | 6,000 m | 200 energy/s |
