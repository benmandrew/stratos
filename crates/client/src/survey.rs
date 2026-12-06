//! Running totals for the HUD, taken from the full state after each tick.
//! They never feed back into any player's decisions.

use sim::{Sim, Vec2};

/// Fighting is counted in cells of this size, in metres, to find the
/// hotspot.
const HOTSPOT_CELL_M: f32 = 400.0;

#[derive(Clone, Debug, Default)]
pub struct Survey {
    /// Units each player has had, counted by new IDs.
    pub spawned: Vec<u64>,
    /// Units each player has lost.
    pub losses: Vec<u64>,
    /// Highest factory tier each player has finished.
    pub tier: Vec<u8>,
    /// Tick at which each player first finished a T2 and a T3 factory.
    pub tier_tick: Vec<[Option<u32>; 2]>,
    /// Units with a weapon target at the last tick.
    pub in_contact: usize,
    /// The cell with the most units in contact at the last tick.
    pub hotspot: Option<Vec2>,
    /// One more than the highest unit ID seen for each player.
    next_id: Vec<u64>,
}

impl Survey {
    pub fn new(players: usize) -> Self {
        Self {
            spawned: vec![0; players],
            losses: vec![0; players],
            tier: vec![0; players],
            tier_tick: vec![[None; 2]; players],
            in_contact: 0,
            hotspot: None,
            next_id: vec![0; players],
        }
    }

    /// Counts units, losses, tiers and fighting, and finds the hotspot.
    pub fn update(&mut self, sim: &Sim) {
        let players = self.spawned.len();
        let u = sim.units();
        let mut alive = vec![0u64; players];
        let mut next = self.next_id.clone();
        for (i, &o) in u.owners().iter().enumerate() {
            let p = usize::from(o);
            if p >= players {
                continue;
            }
            alive[p] += 1;
            let id = u.ids()[i].0;
            if id >= self.next_id[p] {
                self.spawned[p] += 1;
                next[p] = next[p].max(id + 1);
            }
        }
        self.next_id = next;
        let s = sim.structures();
        for j in 0..s.len() {
            let p = usize::from(s.owners()[j]);
            let def = s.types()[j].def();
            if p < players && def.kind.is_factory() && s.is_complete(j) && def.tier > self.tier[p] {
                self.tier[p] = def.tier;
                if def.tier >= 2 {
                    let slot = &mut self.tier_tick[p][usize::from(def.tier) - 2];
                    slot.get_or_insert(sim.current_tick());
                }
            }
        }
        for p in 0..players {
            self.losses[p] = self.spawned[p] - alive[p];
        }
        let extent = sim.heightmap().extent();
        let cols = (extent.x / HOTSPOT_CELL_M) as usize + 1;
        let rows = (extent.y / HOTSPOT_CELL_M) as usize + 1;
        let mut cells = vec![0u32; cols * rows];
        let mut in_contact = 0;
        for (i, c) in u.combat().iter().enumerate() {
            if !c.weapons.iter().any(|w| w.target.is_some()) {
                continue;
            }
            in_contact += 1;
            let at = u.positions()[i].xy() / HOTSPOT_CELL_M;
            let col = (at.x.max(0.0) as usize).min(cols - 1);
            let row = (at.y.max(0.0) as usize).min(rows - 1);
            cells[row * cols + col] += 1;
        }
        self.in_contact = in_contact;
        self.hotspot = cells
            .iter()
            .enumerate()
            .max_by_key(|&(c, &n)| (n, std::cmp::Reverse(c)))
            .filter(|&(_, &n)| n > 0)
            .map(|(c, _)| {
                Vec2::new((c % cols) as f32 + 0.5, (c / cols) as f32 + 0.5) * HOTSPOT_CELL_M
            });
    }
}
