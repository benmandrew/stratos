# Game design

The user makes the game-design decisions recorded here.

## Goals

- Macro play over unit micro.
- A continuous zoom out to a strategic view of the whole map.
- Large bases.
- Land and air units.
- Hundreds to thousands of units, with a strict performance budget.

## Decisions

- **Mode.** Single player against AI opponents.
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
- **Map props.** None. Rocks and trees are scenery only, with no reclaim.
- **Strategic weapons.** Shield generators that project bubble shields to absorb projectiles, and long-range artillery structures. Both are T3.
- **AI opponents.** One AI personality first. It sees only what its own intel shows. Difficulty comes from resource multipliers and reaction delays. Distinct personalities (rusher, turtle, air-heavy) come later.
- **Defeat.** When a commander dies, all of that player's units and structures are destroyed, leaving wrecks. Destruction starts after a short delay and is spread randomly over a window, so the base does not vanish in one tick. Defaults: a 3 s delay, then a 10 s window.

## Open

- The units themselves: count per tier, roles, costs and speeds.
- Maps: hand-made, generated, or both.
- Control scheme and UI layout.
- Art style.

## Future work

- Experimental units: a fourth tier of very large units built by engineers.
- Naval, hover and amphibious units.
- More factions.
- Nukes and anti-nuke defences.
- More AI personalities.
