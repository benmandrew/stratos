# Units

Provisional values, chosen to fit the design decisions in [game-design.md](game-design.md). The source of truth is `crates/sim/src/unit_types.rs`. Speed is in m/s and build time in seconds. Damage is per hit, or per tick for beams.

| Unit | Tier | Health | Speed | Mass | Energy | Build | Weapon: kind, range, damage, reload |
|---|---|---|---|---|---|---|---|
| Engineer | 1 | 150 | 9 | 50 | 250 | 8 | none |
| Scout | 1 | 80 | 18 | 20 | 80 | 4 | machine gun: direct, 80 m, 5, 0.5 s |
| Light tank | 1 | 300 | 11 | 60 | 300 | 10 | light cannon: direct, 140 m, 20, 1 s |
| Light artillery | 1 | 200 | 8 | 90 | 450 | 14 | howitzer: ballistic, 60–450 m, 90 (blast radius 8), 4 s |
| Mobile anti-air | 1 | 250 | 10 | 70 | 350 | 10 | autocannon: direct, air only, 220 m, 15 (blast radius 4), 0.5 s |
| Air scout | 1 | 60 | 55 | 30 | 600 | 6 | none |
| Interceptor | 1 | 250 | 45 | 80 | 1,200 | 12 | air cannons: direct, air only, 140 m, 20, 0.5 s |
| Light bomber | 1 | 350 | 32 | 140 | 2,000 | 18 | bomb: drop, 500 m, 250 (blast radius 15), 4 s |
| Engineer | 2 | 500 | 8 | 150 | 900 | 20 | none |
| Main battle tank | 2 | 1,400 | 9 | 200 | 1,000 | 30 | heavy cannon: direct, 170 m, 120, 1.5 s |
| Mobile missile launcher | 2 | 600 | 8 | 130 | 800 | 25 | missile: homing, 80–650 m, 150 (blast radius 4), 6 s |
| Mobile flak | 2 | 900 | 9 | 125 | 700 | 22 | flak: direct, air only, 280 m, 45 (blast radius 10), 1 s |
| Gunship | 2 | 900 | 20 | 300 | 3,500 | 35 | pulse laser: instant, 120 m, 30, 0.5 s |
| Transport | 2 | 1,200 | 25 | 180 | 2,500 | 30 | none |
| Engineer | 3 | 1,500 | 6 | 450 | 3,000 | 45 | none |
| Assault walker | 3 | 6,000 | 6 | 600 | 4,000 | 80 | siege cannon: direct, 220 m, 300 (blast radius 3), 2 s; heavy beam: instant, 160 m, 14 per tick for 10 ticks, 1 s |
| Mobile heavy artillery | 3 | 1,500 | 5 | 240 | 2,000 | 60 | howitzer: ballistic, 150–1,000 m, 500 (blast radius 20), 8 s |
| Heavy anti-air | 3 | 2,600 | 7 | 220 | 1,800 | 45 | SAM: homing, air only, 400 m, 160, 2 s |
| Sniper | 3 | 1,500 | 8 | 220 | 1,800 | 50 | rail rifle: direct, 600 m, 900, 6 s, shot speed 400 m/s |
| Air-superiority fighter | 3 | 1,800 | 55 | 200 | 4,000 | 40 | air-to-air missile: homing, air only, 300 m, 200, 2 s |
| Strategic bomber | 3 | 4,000 | 35 | 720 | 12,000 | 90 | heavy bomb: drop, 700 m, 2,500 (blast radius 30), 6 s |
| Heavy gunship | 3 | 5,000 | 16 | 880 | 10,000 | 90 | beam: instant, 150 m, 24 per tick for 10 ticks, 1.5 s |

A bomb's range is the distance at which the bomber picks a target; it releases when the predicted landing point is on the target.
